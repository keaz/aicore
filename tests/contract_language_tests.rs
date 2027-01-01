//! `old(e)`, `forall`, `exists`, loop invariants and `decreases` (VERIFY-T4, #490).
//!
//! `tests/contract_loop_proof_tests.rs` compares the proofs about loops and recursion
//! with real runs. `tests/contract_solver_tests.rs` has the tests with `z3`.

use std::collections::BTreeSet;
use std::process::{Command, Output};

use liyana::diagnostics::Severity;
use tempfile::tempdir;

mod support;

use support::library::driver::run_frontend;
use support::library::formatter::format_source;

fn aic(args: &[&str], source: &str) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    Command::new(support::liyana())
        .args(args)
        .arg(&file)
        .output()
        .expect("run aic")
}

/// Runs the statements `body` in `main`, with the functions `items`. Gives the lines that
/// they print, and the last line of a panic. A leak is an error.
fn run(items: &str, body: &str) -> (Vec<String>, Option<String>) {
    run_in(
        "fn main() -> Int effects { io } capabilities { io }",
        items,
        body,
    )
}

/// The same, with the head `main` of the function.
fn run_in(main: &str, items: &str, body: &str) -> (Vec<String>, Option<String>) {
    let imports = [
        "io", "iterator", "panic", "range", "string", "traits", "vec",
    ];
    let imports = imports.map(|module| format!("import std.{module};\n"));
    let source = format!("{}{items}\n{main} {{\n{body}\n0\n}}\n", imports.concat());
    let output = aic(&["run", "--check-leaks"], &source);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    // A caught panic writes its message too.
    let mut panics = stderr.lines().filter(|it| it.contains("Liyana panic"));
    let panic = panics.next_back().filter(|_| !output.status.success());
    assert!(
        output.status.success() || panic.is_some(),
        "{stdout}{stderr}"
    );
    let lines = stdout.lines().map(str::to_string);
    // The compiler writes its notes to the same place.
    let is_note = |line: &String| {
        let start = line.trim_start();
        ["note[", "-->", "help:", "warning["]
            .iter()
            .any(|it| start.starts_with(it))
    };
    let lines = lines.filter(|line| !is_note(line)).collect();
    (lines, panic.map(str::to_string))
}

fn assert_prints(items: &str, body: &str, expected: &[&str]) {
    let (lines, panic) = run(items, body);
    assert_eq!(panic, None);
    assert_eq!(lines, expected);
}

/// Checks that each statement panics, because the function `owner` breaks a clause of
/// `kind`. All statements are in programs of their own.
fn assert_panics(items: &str, cases: &[(&str, &str, &str)]) {
    for (statement, kind, owner) in cases {
        let (lines, panic) = run(items, statement);
        let expected = format!("contract_violation{{kind:{kind},owner:{owner}}}");
        let panic = panic.unwrap_or_else(|| panic!("no panic: {statement} {lines:?}"));
        assert!(panic.contains(&expected), "{statement}: {panic}");
    }
}

/// The diagnostics of a program with these severities: the code, the message, and the text
/// that they are about.
fn diagnostics(source: &str, severities: &[Severity]) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    let source = match source.contains("fn main()") {
        true => source.to_string(),
        false => format!("{source}\nfn main() -> Int {{ 0 }}\n"),
    };
    std::fs::write(&file, &source).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    let found = front.diagnostics.iter();
    let found = found.filter(|it| severities.contains(&it.severity));
    let texts = found.map(|it| {
        let text = it
            .spans
            .first()
            .map_or("", |span| &source[span.start..span.end]);
        format!("{} {} | {text}", it.code, it.message)
    });
    texts.collect()
}

/// Runs each case in one program with `items`. A case is a name, an expression of type
/// `Int`, and its value or the end of the message of its panic.
fn assert_outcomes(items: &str, cases: &[(&str, &str)]) {
    let say = "fn say(r: Result[Int, PanicInfo]) -> () effects { io } capabilities { io } {
    println_str(match r { Ok(n) => f\"{n}\", Err(e) => e.message })
}";
    let calls = cases.iter();
    let calls = calls.map(|(call, _)| format!("say(panic.catch(|| -> Int {{ {call} }}));"));
    let body = calls.collect::<Vec<_>>().join("\n");
    let (lines, panic) = run(&format!("{items}\n{say}"), &body);
    assert_eq!(panic, None);
    assert_eq!(lines.len(), cases.len(), "{lines:#?}");
    for ((call, expected), line) in cases.iter().zip(&lines) {
        assert!(line.ends_with(expected), "{call}: {line}");
    }
}

/// The help texts of the errors with the code `code`.
fn help_of(source: &str, code: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, format!("{source}\nfn main() -> Int {{ 0 }}\n")).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    let found = front.diagnostics.iter().filter(|it| it.code == code);
    found.flat_map(|it| it.help.clone()).collect()
}

fn assert_messages(source: &str, expected: &[&str]) {
    let severities = [Severity::Error, Severity::Warning];
    assert_eq!(diagnostics(source, &severities), expected, "{source}");
}

#[test]
fn a_message_shows_a_conversion_as_the_program_writes_it() {
    let source = "fn p(n: Int8) -> Int requires n as Int > 3 && -(n as Int) < 9 { 1 }
fn q(n: Int) -> Int requires n.wrapping_add(1) > 4 requires (n + 1).saturating_to_i8() > 3i8
    requires n.to_f64() > 1.5 { 1 }
fn main() -> Int { p(1) + q(2) }";
    let found = diagnostics(source, &[Severity::Error, Severity::Note]).join("\n");
    assert!(
        found.contains("'p' requires `n as Int > 3`, but `n` is `1` here"),
        "{found}"
    );
    assert!(!found.contains('$'), "{found}");
}

/// The clauses that the compiler proves, without those of `requires`. One that says
/// nothing (`E4018`) is proved too.
fn proved(source: &str) -> Vec<String> {
    let errors = diagnostics(source, &[Severity::Error]);
    assert!(errors.is_empty(), "{errors:#?}");
    let notes = diagnostics(source, &[Severity::Note, Severity::Warning]);
    let is_proof = |it: &&String| it.starts_with("E4005 ") || it.starts_with("E4018 ");
    let notes = notes.iter().filter(is_proof);
    notes
        .map(|it| it.rsplit_once(" | ").expect("a clause").1.to_string())
        .collect()
}

#[test]
fn old_is_the_value_from_before_the_call() {
    let items = r#"
struct Shelf { items: Vec[Int], name: String, count: Int } invariant count >= 0
impl Shelf {
    fn put(&mut self, item: Int) -> ()
        ensures self.items.len() == old(self.items.len()) + 1
        ensures self.items[..self.count - 1] == old(self.items)
        ensures self.name == old(self.name) + "x" && self.count == old(self.count + 1)
    {
        self.items = self.items.push(item);
        self.name = self.name + "x";
        self.count += 1;
    }
    fn early(&mut self, k: Int) -> Int ensures result == old(self.count) + k {
        let before = self.count;
        if k > 3 { self.count = 0; return before + k; };
        self.count = 9;
        before + k
    }
    fn wrong(&mut self) -> Int ensures self.count > old(self.count) || result == 0 {
        if self.count > 1 { return 1; };
        self.count += 1;
        2
    }
}
fn bump(c: RefMut[Int]) -> Int ensures *c == old(*c) + 1 && result == old(*c) {
    let before = *c;
    *c = before + 1;
    before
}
fn share(a: Int, b: Int) -> Int ensures b == 0 || result == old(a / b) { if b == 0 { 0 } else { a / b } }
"#;
    let shelf = "let mut s = Shelf { items: vec.new_vec(), name: \"n\", count: 0 };";
    let body = format!(
        "{shelf} s.put(1); s.put(2); println_str(s.name);
let mut n = 4; println_int(bump(&mut n) + n);
println_int(s.early(5)); println_int(s.early(1)); println_int(s.count);
println_int(share(9, 2));"
    );
    assert_prints(items, &body, &["nxx", "9", "7", "1", "9", "4"]);
    let wrong = format!("{shelf} s.wrong(); s.wrong(); s.wrong();");
    assert_panics(items, &[(&wrong, "ensures", "Shelf::wrong")]);
    // The value is worked out when the call starts, before the rest of the clause.
    let (_, panic) = run(items, "let _ = share(1, 0);");
    assert!(panic.is_some_and(|it| it.contains("division by zero")));
}

#[test]
fn old_is_an_ordinary_name_outside_of_ensures() {
    let items = "fn old(n: Int) -> Int { n * 2 }
fn own(n: Int) -> Int ensures result == n * 2 { old(n) }";
    assert_prints(items, "println_int(own(4));", &["8"]);
}

#[test]
fn a_wrong_use_of_old_is_an_error() {
    assert_messages(
        "import std.vec;
import std.map;
fn a(n: Int) -> Int ensures result > old(result) { n + 1 }
fn b(n: Int) -> Int ensures old(old(n)) == n { n }
fn c(n: Int, xs: Vec[Int]) -> Int ensures xs.all(|x| old(x) > n) { n }
fn d(m: Map[Int, Int]) -> Int ensures old(m).size() == 1 { 1 }
fn e(r: RefMut[Int]) -> Int ensures *old(r) == 1 { 1 }
fn f(n: Int) -> Int requires old(n) == 1 { n }
fn g(n: Int) -> Int { old(n) }
fn h(n: Int) -> Int ensures old(n) { n }",
        &[
            "E4010 `result` has no value when the function starts, so `old` cannot use it | result",
            "E4010 `old` stands inside of another `old` | old(n)",
            "E4010 `x` has no value when the function starts, so `old` cannot use it | x",
            "E4010 `old` cannot keep a 'Map[Int, Int]', because it has one owner | old(m)",
            "E4010 `old` cannot keep a 'RefMut[Int]': what it refers to can change | old(r)",
            "E2002 contracts must be pure: the `RefMut` 'r' lets other code change the value | r",
            "E4010 `old` is only in an `ensures` clause | old",
            "E4010 `old` is only in an `ensures` clause | old",
            "E1201 ensures contract must have type Bool | old(n)",
        ],
    );
}

#[test]
fn old_shows_what_to_write_for_one_element() {
    let source = "import std.traits;
import std.vec;
struct Row { cells: Vec[Int] }
trait Drop[T] { fn drop(self: T) -> (); }
struct Lone { k: Int }
impl Drop[Lone] { fn drop(self: Lone) -> () { } }
struct Sheet { rows: Vec[Row], lone: Vec[Lone] }
fn a(xs: RefMut[Vec[Int]]) -> Int ensures forall i in 0..2 { xs[i] == old(xs[i]) } { 1 }
fn b(xs: Vec[Int]) -> Int ensures forall i in 0..2 { old(xs[i + 1]) > 0 } { 1 }
impl Sheet {
    fn c(&mut self) -> () ensures forall i in 0..2 { old(self.rows[i].cells[0]) > 0 } { }
    fn d(&mut self) -> () ensures forall i in 0..2 { old(self.lone[i].k) > 0 } { }
}
fn e(o: Option[Int]) -> Int ensures match o { Some(v) => old(v) > 0, None => true } { 1 }
fn f(xs: Vec[Int]) -> Int ensures xs.all(|x| old(x) > 0) { 1 }";
    let help = help_of(source, "E4010").join("\n");
    let expected = [
        "`old(*xs)[i]`",
        "`old(xs)[i + 1]`",
        "`old(self.rows)[i].cells[0]`",
        "`old(self.lone.clone())[i].k`",
        "take the old value that `v` comes from",
        "take the old value that `x` comes from",
    ];
    for text in expected {
        assert!(help.contains(text), "no {text} in:\n{help}");
    }
}

/// The forms that the help of `E4010` shows. A second owner of a vector that changes is
/// where memory gets lost.
#[test]
fn the_old_value_of_a_whole_vector_is_a_copy() {
    let items = r#"
fn double(xs: RefMut[Vec[Int]]) -> Int
    ensures forall i in 0..xs.len() { xs[i] == old(xs.clone())[i] * 2 }
{
    let mut ys = *xs;
    for i in 0..ys.len() { ys = vec.set(ys, i, ys[i] * 2); }
    *xs = ys;
    ys.len()
}
fn first(xs: RefMut[Vec[Int]]) -> Int ensures old(*xs)[0] == result {
    let first = xs[0];
    *xs = vec.set(*xs, 0, 77);
    first
}
fn grow(xs: RefMut[Vec[String]], early: Bool) -> Int
    ensures forall i in 0..old(xs.len()) { xs[i] == old(xs.clone())[i] }
{
    if early { return 0; }
    *xs = xs.push("new");
    xs.len()
}
fn broken(xs: RefMut[Vec[String]]) -> Int
    ensures forall i in 0..old(xs.len()) { xs[i] == old(xs.clone())[i] }
{
    *xs = vec.set(*xs, 1, f"b{xs.len()}");
    1
}
struct Bag { items: Vec[Int] }
impl Bag {
    fn bump(&mut self) -> ()
        ensures forall i in 0..self.items.len() { self.items[i] == old(self.items)[i] + 1 }
    {
        for i in 0..self.items.len() { self.items = vec.set(self.items, i, self.items[i] + 1); }
    }
}
"#;
    let texts = r#"let mut t = [f"x{1}", f"y{2}"];"#;
    assert_outcomes(
        items,
        &[
            ("let mut a = [1, 2, 3]; double(&mut a) * 10 + a[2]", "36"),
            ("let mut a = [5, 2]; first(&mut a) * 100 + a[0]", "577"),
            (&format!("{texts} grow(&mut t, true) + t.len()"), "2"),
            (&format!("{texts} grow(&mut t, false) + t.len()"), "6"),
            (
                &format!("{texts} broken(&mut t)"),
                "ensures failed in broken for `i` = 1",
            ),
            (
                "let mut b = Bag { items: [3, 4] }; b.bump(); b.items[1]",
                "5",
            ),
        ],
    );
}

#[test]
fn each_way_out_of_a_function_compares_with_the_old_value() {
    let items = r#"
struct Count { count: Int, name: String }
impl Count {
    fn up(&mut self, n: Int) -> Int
        ensures self.count == old(self.count) + n && result == old(self.count)
    {
        let before = self.count;
        if n == 1 { self.count += 1; return before; }
        if n == 13 { return before; }
        self.count += n;
        before
    }
    fn take(&mut self, n: Option[Int]) -> Option[Int]
        ensures self.count == old(self.count) || self.count == old(self.count) + 7
    {
        self.name = self.name + "x";
        let n = n?;
        self.count += n;
        Some(n)
    }
}
fn add(x: RefMut[Int], n: Option[Int]) -> Option[Int] ensures *x == old(*x) + 2 {
    *x += 1;
    let n = n?;
    *x += n;
    Some(n)
}
fn or_zero(n: Option[Int]) -> Int { match n { Some(n) => n, None => 0 } }
"#;
    let count = "let mut c = Count { count: 1, name: f\"n{1}\" };";
    let with = |rest: &str| format!("{count} {rest}");
    assert_outcomes(
        items,
        &[
            (&with("c.up(1) * 10 + c.count"), "12"),
            (&with("c.up(4) * 10 + c.count"), "15"),
            (&with("c.up(13)"), "ensures failed in Count::up"),
            (&with("or_zero(c.take(None)) + c.count"), "1"),
            (&with("or_zero(c.take(Some(7))) + c.count"), "15"),
            (
                &with("or_zero(c.take(Some(8)))"),
                "ensures failed in Count::take",
            ),
            ("let mut x = 3; or_zero(add(&mut x, Some(1))) + x", "6"),
            (
                "let mut x = 3; or_zero(add(&mut x, None))",
                "ensures failed in add",
            ),
        ],
    );
}

/// A parameter of an `async fn` is a value, so `old` has the value from the call, also
/// after an `await`.
#[test]
fn an_async_function_has_old_values() {
    let items = r#"
struct Count { count: Int, name: String }
impl Count {
    async fn later(self: Count, n: Int) -> Int
        ensures result == old(self.count) + n && old(self.name) == "n1"
    {
        if n == 3 { return 4; }
        await wait(n) + self.count
    }
}
async fn wait(n: Int) -> Int { n }
async fn add(x: Int, n: Option[Int]) -> Option[Int]
    ensures match result { Some(r) => r == old(x + 1) + 3, None => old(x) == 3 }
{
    let mut y = await wait(x);
    y += n?;
    Some(y)
}
fn or_zero(n: Option[Int]) -> Int { match n { Some(n) => n, None => 0 } }
"#;
    let main =
        "async fn main() -> Int effects { io, concurrency } capabilities { io, concurrency }";
    let count = "let c = Count { count: 1, name: f\"n{1}\" };";
    let right = "println_int(await c.later(3)); println_int(or_zero(await add(3, None)));
println_int(or_zero(await add(3, Some(4))));";
    let (lines, panic) = run_in(main, items, &format!("{count} {right}"));
    assert_eq!((lines.join(" ").as_str(), panic), ("4 0 7", None));
    let wrong = [
        (
            "println_int(or_zero(await add(4, None)));",
            "ensures failed in add",
        ),
        (
            "println_int(or_zero(await add(4, Some(1))));",
            "ensures failed in add",
        ),
        (
            "let c = Count { count: 1, name: f\"m{1}\" }; println_int(await c.later(2));",
            "ensures failed in Count::later",
        ),
    ];
    for (body, expected) in wrong {
        let (_, panic) = run_in(main, items, body);
        let panic = panic.unwrap_or_default();
        assert!(panic.ends_with(expected), "{body}: {panic}");
    }
}

/// Before #490, `old(n)` in such a clause called the function of the program.
#[test]
fn a_function_named_old_cannot_stand_in_a_clause() {
    let message = "E4010 `old` in an `ensures` clause is the value from before the call, \
                   and not the function `old` of this program | old";
    let hidden = "E4010 `old` in an `ensures` clause is the value from before the call, \
                  and not the parameter `old` | old";
    let source = "fn old(n: Int) -> Int { n * 100 }
fn a(n: Int) -> Int ensures old(n) == 1 { 1 }
fn b(n: Int) -> Int requires old(n) > 0 { old(n) }
trait T[S] { fn m(self: S, n: Int) -> Int ensures result > old(n); }";
    let found = diagnostics(source, &[Severity::Error]);
    let of_old = found.iter().filter(|it| it.starts_with("E4010 "));
    let of_old = of_old.collect::<Vec<_>>();
    assert_eq!(of_old.len(), 2, "{found:#?}");
    assert!(
        of_old.iter().all(|it| it.starts_with(message)),
        "{found:#?}"
    );
    let help = help_of(source, "E4010");
    assert!(
        help.iter().all(|it| it.contains("another name")),
        "{help:?}"
    );
    let source = "fn a(old: Fn(Int) -> Int, n: Int) -> Int ensures old(n) == result { n }";
    let found = diagnostics(source, &[Severity::Error]);
    assert!(found.iter().any(|it| it.starts_with(hidden)), "{found:#?}");
    // A number with this name cannot be called, so nobody can mean it.
    assert_prints(
        "fn a(old: Int) -> Int ensures old(old) == result { old }",
        "println_int(a(4));",
        &["4"],
    );
}

#[test]
fn a_proof_knows_the_old_value_of_what_cannot_change() {
    let source = "fn f(n: Int) -> Int requires n > 3 ensures old(n) > 2 ensures old(n + 1) > 2 { n }
struct Acct { bal: Int }
impl Acct {
    fn pay(&mut self, n: Int) -> () requires n > 0 ensures self.bal < old(self.bal) { self.bal -= n; }
}";
    // `n + 1` can panic.
    assert_eq!(proved(source), ["old(n) > 2"]);
}

/// A local in a clause of an `async fn` had no type in the build, so a program that
/// `liyana check` accepted did not build.
#[test]
fn a_clause_of_an_async_function_has_locals() {
    let items = "async fn wait(n: Int) -> Int
    requires if n > 0 { let k = n; k > 0 } else { true }
    ensures result == if n > 0 { let k = n; k } else { n }
    ensures old(n + 1) == result + 1
{ n }";
    let source = format!(
        "import std.io;\n{items}\nasync fn main() -> Int effects {{ io }} capabilities {{ io }} \
         {{ println_int(await wait(4)); 0 }}\n"
    );
    let output = aic(&["run"], &source);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert_eq!(stdout.lines().last(), Some("4"));
}

#[test]
fn forall_and_exists_look_at_each_value() {
    let items = r#"
struct Grid { cells: Vec[Int] }
impl Grid {
    fn bump(&mut self, at: Int) -> ()
        requires at >= 0 && at < self.cells.len()
        ensures forall i in 0..self.cells.len() { i == at || self.cells[i] == old(self.cells)[i] }
        ensures exists x in self.cells { x > 0 }
    {
        let mut cells = self.cells;
        cells[at] = cells[at] + 1;
        self.cells = cells;
    }
}
fn find(xs: Vec[Int], y: Int) -> Int
    ensures result == -1 && !exists x in xs { x == y } || result >= 0 && xs[result] == y
{
    for i in 0..xs.len() { if xs[i] == y { return i; }; };
    -1
}
fn is_sorted(xs: Vec[Int]) -> Bool {
    forall i in 0..xs.len() { forall j in i..xs.len() { xs[i] <= xs[j] } }
}
fn positive(xs: Vec[Int]) -> Int requires forall x in xs { x > 0 } { xs.len() }
fn same(xs: Vec[Int]) -> Vec[Int] ensures forall i in 0..xs.len() { result[i] == xs[i] } {
    if xs.len() > 2 { [1, 2, 3] } else { xs }
}
fn seen(n: Int) -> Bool effects { io } capabilities { io } { println_int(n); n == 2 }
"#;
    let body = "
let xs = [3, 1, 2];
println_int(find(xs, 2)); println_int(find(xs, 7));
println_bool(is_sorted(xs)); println_bool(is_sorted([1, 1, 9]));
let mut g = Grid { cells: [0, 0, 0] }; g.bump(1); println_int(g.cells[1]);
println_bool(forall _ in 0..0 { false }); println_bool(exists _ in 0..0 { true });
println_bool(exists c in 'a'..='z' { c == 'q' });
println_bool(forall x in xs { let y = x * 2; y % 2 == 0 } && exists x in xs { x == 3 });
println_bool(exists n in 0..9 { seen(n) }); println_bool(forall n in 2..9 { seen(n) });
let exists = 4; let forall = exists + 1; println_int(forall);
let f = |n: Int| -> Bool { exists i in 0..n { i == 3 } }; println_bool(f(4));
while exists i in 0..3 { i == 9 } { };
if forall i in 0..3 { i < 9 } { println_int(positive([4, 5])); };
match forall i in 0..3 { i < 9 } { true => println_int(1), false => println_int(2) };";
    assert_prints(
        items,
        body,
        // `exists` stops at the first value that fits, and `forall` at the first other one.
        &[
            "2", "-1", "false", "true", "1", "true", "false", "true", "true", "0", "1", "2",
            "true", "2", "3", "false", "5", "true", "2", "1",
        ],
    );
    assert_panics(
        items,
        &[
            ("let _ = positive([4, 0]);", "requires", "positive"),
            ("let _ = same([1, 2, 4]);", "ensures", "same"),
        ],
    );
}

/// The panic of a clause names the element that breaks it.
#[test]
fn a_panic_names_the_value_that_a_quantifier_stops_at() {
    let items = r#"
#[derive(Debug)]
struct Row { cells: Vec[Int] } invariant forall c in cells { c != 13 }
struct Plain { n: Int, name: String }
trait Drop[T] { fn drop(self: T) -> (); }
struct Lone { k: Int, name: String }
impl Drop[Lone] { fn drop(self: Lone) -> () { } }
fn a(xs: Vec[Int]) -> Int requires forall x in xs { x > 0 } { 1 }
fn b(n: Int, k: Int) -> Int ensures result == 1 && forall i in 0..n { i != k } { 1 }
fn c(n: Int, k: Int) -> Int requires exists i in 0..n { i == k } { 1 }
fn d(n: Int, k: Int) -> Int requires !exists i in 0..=n { i == k } { 1 }
fn e(rows: Vec[Row]) -> Int
    requires forall i in 0..rows.len() { rows[i].cells.len() > 0 && forall c in rows[i].cells { c < 10 } }
{ 1 }
fn f(names: Vec[String]) -> Int requires forall name in names { name != "a\n{b}" } { 1 }
fn g(xs: Vec[Int], k: Int) -> Int requires k > 5 || forall x in xs { x > 0 } { 1 }
fn h(ps: Vec[Plain]) -> Int requires forall p in ps { p.n > 0 } { 1 }
fn k(xs: Vec[Int], k: Int) -> Int requires forall x in xs { x > 0 } == (k > 0) { 1 }
fn short(s: String) -> Bool { s.len() < 4 }
fn m(xs: Vec[Vec[String]], k: Bool) -> Int
    requires if k { forall x in xs { forall y in x { short(y) } } } else { !exists x in xs { x.len() == 1 } }
{ 1 }
fn o(xs: Vec[Option[String]]) -> Int
    requires !exists x in xs { match x { Some(s) => short(s), None => false } }
{ 1 }
fn l(ps: Vec[Lone]) -> Int ensures forall p in ps { p.k > 1 } { 1 }
fn r(rows: Vec[Row]) -> Int ensures forall row in rows { row.cells.len() > 1 } { 1 }
fn t[T](xs: Vec[Option[T]], n: Int) -> Int ensures forall x in xs { n > 0 } { 1 }
fn u(n: Int) -> Int requires forall _ in 0..n { n < 3 } { 1 }
fn w(n: Int) -> Int { let mut i = 0; while i < n invariant forall k in 0..i { k < 2 } { i += 1; } i }
fn id(n: Int) -> Int { n }
"#;
    assert_outcomes(
        items,
        &[
            ("a([3, -4, -5])", "requires failed in a for `x` = -4"),
            ("b(4, 3)", "ensures failed in b for `i` = 3"),
            // No single value is wrong here.
            ("c(id(4), 7)", "requires failed in c"),
            ("d(id(4), 4)", "requires failed in d for `i` = 4"),
            (
                "e([Row { cells: [1] }, Row { cells: [2, 30] }])",
                "requires failed in e for `i` = 1, `c` = 30",
            ),
            (
                "e([Row { cells: [1] }, Row { cells: [] }])",
                "requires failed in e for `i` = 1",
            ),
            (
                "f([f\"x{1}\", string.repeat(\"a\\n\", 1) + \"{b}\"])",
                r#"requires failed in f for `name` = "a\n{b}""#,
            ),
            // The right side runs only when it decides.
            ("g([1, -1], id(3))", "requires failed in g for `x` = -1"),
            ("k([1, -1], id(3))", "requires failed in k"),
            (
                "m([[f\"a{1}\"], [f\"b{1}\", f\"abc{2}\"]], true)",
                r#"requires failed in m for `x` = ["b1", "abc2"], `y` = "abc2""#,
            ),
            (
                "m([[f\"a{1}\"]], false)",
                "requires failed in m for `x` = [\"a1\"]",
            ),
            (
                "o([Some(f\"a{1}\"), None])",
                "requires failed in o for `x` = Some(\"a1\")",
            ),
            (
                "h([Plain { n: 0, name: f\"q{1}\" }])",
                "requires failed in h for `p` = <Plain>",
            ),
            (
                "l([Lone { k: 2, name: f\"q{1}\" }, Lone { k: 1, name: f\"r{1}\" }])",
                "ensures failed in l for `p` = <Lone>",
            ),
            (
                "r([Row { cells: [1, 2] }, Row { cells: [5] }])",
                "ensures failed in r for `row` = Row { cells: [5] }",
            ),
            (
                "Row { cells: [1, id(13)] }.cells.len()",
                "invariant failed in Row for `c` = 13",
            ),
            (
                "t([Some(f\"a{1}\")], 0)",
                "ensures failed in t for `x` = Some(\"a1\")",
            ),
            ("u(id(4))", "requires failed in u"),
            ("w(9)", "loop_invariant failed in w for `k` = 2"),
            ("w(2) + a([1, 2]) + d(id(4), 5) + c(id(4), 2)", "5"),
        ],
    );
}

#[test]
fn a_quantifier_in_a_clause_has_no_effects() {
    let source = "import std.io;
import std.iterator;
import std.vec;
struct Loud { n: Int }
impl Iterator[Loud] {
    type Item = Int;
    fn next(self: Loud) -> IterStep[Int, Loud] effects { io } capabilities { io } {
        println_int(self.n);
        IterStep { item: None, iter: self }
    }
}
fn log(n: Int) -> Bool effects { io } capabilities { io } { println_int(n); n > 1 }
fn all(n: Int) -> Vec[Int] effects { io } capabilities { io } { println_int(n); [n] }
fn a(x: Loud) -> Int ensures forall i in x { i > 0 } { 1 }
fn b(n: Int, f: Fn(Int) -> Bool effects { io }) -> Int ensures forall i in 0..n { f(i) } { 1 }
fn c(n: Int) -> Int requires forall i in 0..n { log(i) } { 1 }
fn d(n: Int) -> Int requires exists i in all(n) { i > 0 } { 1 }
struct S { n: Int } invariant forall i in 0..n { log(i) }
fn e(n: Int) -> Int { let mut i = 0; while i < n invariant exists k in 0..n { log(k) } { i += 1; } i }
fn f(xs: RefMut[Vec[Int]]) -> Int requires forall i in 0..2 { *xs = [i]; true } { 1 }";
    let found = diagnostics(source, &[Severity::Error]);
    let next = "E1108 method 'Iterator.next' does not match trait signature: \
                it has effects that the trait does not declare: io";
    assert!(found.iter().any(|it| it.starts_with(next)), "{found:#?}");
    let impure = found.iter().filter(|it| it.starts_with("E2002 "));
    let places = impure.map(|it| it.rsplit_once(" | ").expect("a place").1);
    let places = places.collect::<BTreeSet<_>>();
    let expected = [
        "forall i in x { i > 0 }",
        "f(i)",
        "log(i)",
        "all(n)",
        "log(k)",
        "*xs = [i];",
    ];
    assert_eq!(places, BTreeSet::from(expected), "{found:#?}");
}

#[test]
fn a_wrong_condition_of_a_quantifier_is_an_error() {
    assert_messages(
        "import std.vec;
fn a(xs: Vec[Int]) -> Bool { forall x in xs { x } }
fn b(xs: Vec[Int]) -> Bool { exists x in xs { if x > 3 { return true; }; false } }
fn c(xs: Vec[Int]) -> Bool { forall x in xs { while true { break; }; if x == 2 { break }; true } }
fn d(xs: Vec[Int]) -> Bool { forall x in xs { } }
fn e(xs: Vec[Option[Int]]) -> Option[Bool] { Some(forall x in xs { x? > 1 }) }
fn f(xs: Vec[Int]) -> Bool { forall x in xs { y > 1 } }",
        &[
            "E4014 the condition of `forall` must have type Bool | x",
            "E4014 `return` cannot leave the condition of `exists` | return true;",
            "E4014 `break` cannot leave the condition of `forall` | break",
            "E4014 the condition of `forall` must have type Bool | { }",
            "E4014 `?` cannot leave the condition of `forall` | x?",
            "E1208 unknown symbol 'y' | y",
        ],
    );
}

#[test]
fn a_proof_about_a_range_takes_the_check_away() {
    let source = "import std.vec;
fn a(n: Int) -> Int requires n > 0 && n < 100 ensures forall i in 0..n { i + n > 0 } { n }
fn b(n: Int) -> Int ensures exists i in 0..3 { i < 5 } { n }
fn c(n: UInt8) -> Int requires n < 250 ensures forall i in 0..n { i + 6 > 5 } { 1 }";
    let clauses = [
        "forall i in 0..n { i + n > 0 }",
        "exists i in 0..3 { i < 5 }",
        "forall i in 0..n { i + 6 > 5 }",
    ];
    assert_eq!(proved(source), clauses);
    // Each of these can be false, can panic, or needs more than ranges.
    let source = "import std.vec;
fn a(n: Int) -> Int ensures exists i in 0..n { i >= 0 } { n }
fn b(n: Int) -> Int requires n > 0 && n < 50 ensures forall i in 0..=n { i < 10 } { n }
fn c(xs: Vec[Int]) -> Int requires forall x in xs { x > 0 } ensures forall x in xs { x > 0 } { 1 }
fn d(n: Int) -> Int requires n < 100 ensures forall i in 0..n { 100 / (5 - i) > 0 || i > 4 } { n }
fn e(n: UInt8) -> Int ensures forall i in 0..n { i + 6 > 5 } { 1 }";
    assert_eq!(proved(source), [""; 0]);
}

const LOOPS: &str = r#"
fn sum_to(n: Int) -> Int requires n >= 0 {
    let mut i = 0;
    let mut total = 0;
    while i < n invariant 0 <= i invariant i <= n invariant total >= 0 decreases n - i {
        i += 1;
        total += i;
    }
    total
}
fn find(xs: Vec[Int], x: Int) -> Int {
    let mut lo = 0;
    let mut hi = xs.len();
    while lo < hi invariant 0 <= lo && hi <= xs.len() decreases hi - lo {
        let mid = lo + (hi - lo) / 2;
        if xs[mid] < x { lo = mid + 1; } else { hi = mid; }
    }
    lo
}
fn nested(n: Int, m: Int) -> Int {
    let mut i = 0;
    let mut count = 0;
    'outer: while i < n invariant i >= 0 decreases n - i {
        i += 1;
        let mut j = 0;
        while j < m decreases m - j {
            j += 1;
            if j == 3 { continue 'outer; }
            if i == 9 { break 'outer; }
            count += 1;
        }
    }
    count
}
fn skipping(xs: Vec[Int]) -> Int {
    let mut i = 0;
    let mut sum = 0;
    while i < xs.len() invariant i >= 0 decreases xs.len() - i {
        let x = xs[i];
        i += 1;
        if x < 0 { continue; }
        sum += x;
    }
    sum
}
fn square(n: Int) -> Int {
    let mut i = 0;
    let mut square = 0;
    while i < n invariant square == i * i decreases n - i { square += 2 * i + 1; i += 1; }
    square
}
fn small(n: Int8) -> Int8 {
    let mut i: Int8 = n;
    while i < 10 invariant i >= 0 decreases 10 - i { i += 1; }
    i
}
fn next(n: Int) -> Int { if n > 3 { n - 1 } else { n } }
fn late(n: Int) -> Int {
    let mut i = 0;
    while i < n invariant next(i) < 7 { i += 1; }
    i
}
fn first(n: Int) -> Int {
    let mut i = n;
    while i > 100 invariant next(i) > 0 { i -= 1; }
    i
}
fn stuck(n: Int) -> Int {
    let mut i = n;
    while i > 0 decreases i { i = next(i); }
    i
}
fn negative(n: Int) -> Int {
    let mut i = n;
    while i != 0 decreases i { i = next(i) - 1; }
    i
}
fn collatz(start: Int) -> Int requires start > 0 {
    let mut n = start;
    let mut steps = 0;
    while n != 1 decreases 100 - steps {
        n = if n % 2 == 0 { n / 2 } else { 3 * n + 1 };
        steps += 1;
    }
    steps
}
"#;

#[test]
fn a_loop_with_clauses_runs_like_one_without() {
    let body = "println_int(sum_to(10)); println_int(find([1, 5, 9], 6));
println_int(nested(20, 5)); println_int(skipping([-2, -1, 0, 1, 2, 3]));
println_int(square(12)); println_int(small(7i8) as Int); println_int(late(7));
println_int(first(5)); println_int(stuck(0)); println_int(negative(4)); println_int(collatz(6));";
    let expected = ["55", "2", "16", "6", "144", "10", "7", "5", "0", "0", "8"];
    assert_prints(LOOPS, body, &expected);
}

#[test]
fn a_wrong_clause_of_a_loop_panics() {
    assert_panics(
        LOOPS,
        &[
            ("let _ = late(8);", "loop_invariant", "late"),
            // The loop looks at the invariant before its condition.
            ("let _ = first(0);", "loop_invariant", "first"),
            ("let _ = small(-1i8);", "loop_invariant", "small"),
            ("let _ = stuck(5);", "decreases", "stuck"),
            ("let _ = negative(-2);", "decreases", "negative"),
            ("let _ = collatz(27);", "decreases", "collatz"),
        ],
    );
}

#[test]
fn a_proved_clause_of_a_loop_has_no_check() {
    let source = format!("import std.vec;\n{LOOPS}");
    let expected = [
        "0 <= i",
        "i <= n",
        "total >= 0",
        "n - i",
        "0 <= lo && hi <= xs.len()",
        "hi - lo",
        "i >= 0",
        "n - i",
        "m - j",
        "i >= 0",
        "xs.len() - i",
        "n - i",
        "10 - i",
    ];
    assert_eq!(proved(&source), expected);
}

/// A clause can be true for each number and panic for some, so its check stays.
#[test]
fn a_clause_that_can_panic_is_not_proved() {
    let source = "import std.vec;
fn a(n: Int) -> Int { let mut i = n; while i < 10 decreases 10 - i { i += 1; } i }
fn b(n: Int, k: Int) -> Int { let mut i = 0; while i < n invariant i - k <= i || i >= 0 { i += 1; } i }
fn c(n: Int, k: Int) -> Int { let mut i = 0; while i < n invariant 9 / k < 3 || i >= 0 { i += 1; } i }
fn d(n: Int, xs: Vec[Int]) -> Int { let mut i = 0; while i < n invariant xs[i] > 0 || i >= 0 { i += 1; } i }
fn e(n: Int8) -> Int { let mut i: Int8 = 0; while i < n invariant i + 100 > i { i += 1; } 0 }
fn f(xs: Vec[Int], i: Int) -> Int decreases xs.len() - i { if i >= xs.len() { 0 } else { f(xs, i + 1) } }";
    assert_eq!(proved(source), [""; 0]);
    // The same with numbers that fit.
    let source = "import std.vec;
fn a(n: Int) -> Int requires n > 0 { let mut i = n; while i < 10 decreases 10 - i { i += 1; } i }
fn b(n: Int, k: Int) -> Int requires k >= 0 { let mut i = 0; while i < n invariant i - k <= i { i += 1; } i }
fn e(n: Int8) -> Int requires n < 20 { let mut i: Int8 = 0; while i < n invariant i + 100 > i { i += 1; } 0 }
fn f(xs: Vec[Int], i: Int) -> Int requires i >= 0 decreases xs.len() - i { if i >= xs.len() { 0 } else { f(xs, i + 1) } }";
    let expected = ["10 - i", "i - k <= i", "i + 100 > i", "xs.len() - i"];
    assert_eq!(proved(source), expected);
}

#[test]
fn a_clause_that_is_always_wrong_is_an_error() {
    assert_messages(
        "fn a(n: Int) -> Int { let mut i = 0; while i < n decreases n - i { n; } i }
fn b(n: Int) -> Int { let mut i = 0; while i < n decreases i - 1 { i += 1; } i }
fn c(n: Int) -> Int { let mut i = 0; while i < n invariant i > 0 { i += 1; } i }
fn d(n: Int) -> Int { let mut i = 0; while i < n invariant i == 0 { i += 1; } i }
fn e(n: Int) -> Int decreases n { if n > 100 { n } else { e(n + 1) } }
fn f(n: Int) -> Int decreases n { if n >= 0 { n } else { f(n - 1) } }",
        &[
            "E4013 the measure `n - i` does not get smaller in this loop | n - i",
            "E4013 the measure `i - 1` does not get smaller in this loop | i - 1",
            "E4012 the invariant `i > 0` is false when the loop starts | i > 0",
            "E4012 the invariant `i == 0` is false after each pass of the loop | i == 0",
            "E4013 the measure `n` of this call of 'e' is not smaller than `n` of 'e', or `n` is negative | e(n + 1)",
            "E4013 the measure `n` of this call of 'f' is not smaller than `n` of 'f', or `n` is negative | f(n - 1)",
        ],
    );
}

const RECURSION: &str = r#"
fn gcd(a: Int, b: Int) -> Int requires a >= 0 && b >= 0 decreases b {
    if b == 0 { a } else { gcd(b, a % b) }
}
fn is_even(n: Int) -> Bool requires n >= 0 decreases n { if n == 0 { true } else { is_odd(n - 1) } }
fn is_odd(n: Int) -> Bool requires n >= 0 decreases n { if n == 0 { false } else { is_even(n - 1) } }
fn ackermann(m: Int, n: Int) -> Int requires m >= 0 && n >= 0 decreases m * 1000 + n {
    if m == 0 { return n + 1; };
    if n == 0 { return ackermann(m - 1, 1); };
    ackermann(m - 1, ackermann(m, n - 1))
}
struct Counter { n: Int, seen: Int }
impl Counter {
    fn down(&mut self, by: Int) -> Int requires by >= 0 decreases by {
        if by == 0 { self.seen } else { self.seen += 1; self.down(by - 1) }
    }
    fn odd(&mut self, by: Int) -> Int decreases by {
        self.n += by;
        if by <= 0 { self.n } else { self.odd(if self.n > 1000 { by } else { by - 1 }) }
    }
}
fn length[T](xs: Vec[T], from: Int) -> Int requires from >= 0 decreases xs.len() - from {
    if from >= xs.len() { 0 } else { 1 + length(xs, from + 1) }
}
fn step(n: Int) -> Int { let mut k = n; if n % 7 == 3 { k += 1; }; k - 1 }
fn walk[T](x: T, n: Int) -> T decreases n { if n <= 0 { x } else { walk(x, step(n)) } }
fn in_closure(n: Int) -> Int decreases n {
    if n <= 0 { return 0; };
    let f = |k: Int| -> Int { 1 + in_closure(k) };
    f(n - 1)
}
fn below(n: Int) -> Int decreases n { if n == -9 { 0 } else { below(step(n)) } }
"#;

#[test]
fn a_recursive_function_with_a_measure_runs_like_one_without() {
    let body = "println_int(gcd(48, 18)); println_bool(is_even(10)); println_int(ackermann(2, 3));
let mut c = Counter { n: 0, seen: 0 };
println_int(c.down(4)); println_int(c.odd(4)); println_int(length([\"a\", \"b\"], 0));
println_int(walk(42, 2)); println_int(in_closure(6));
// The first call can have any measure.
println_int(walk(1, -5)); println_int(below(-9));";
    let expected = ["6", "true", "9", "4", "10", "2", "42", "6", "1", "0"];
    assert_prints(RECURSION, body, &expected);
}

#[test]
fn a_call_whose_measure_is_not_smaller_panics() {
    let odd = "let mut c = Counter { n: 0, seen: 0 }; c.odd(2000);";
    assert_panics(
        RECURSION,
        &[
            ("let _ = walk(1, 5);", "decreases", "walk"),
            (odd, "decreases", "Counter::odd"),
            // The measure of the caller is negative.
            ("let _ = below(0);", "decreases", "below"),
        ],
    );
}

/// The caller hands its measure over for one call. A panic on the way leaves nothing for
/// the next one.
#[test]
fn a_caught_panic_leaves_no_measure_behind() {
    let body = "
for _ in 0..3 {
    let result = panic.catch(|| -> Int { walk(1, 5) });
    println_bool(result.is_err());
    println_int(walk(7, 9 - 7));
};
let inner = panic.catch(|| -> Int { in_closure(3) + walk(1, 4) });
println_bool(inner.is_err()); println_int(in_closure(50));";
    let expected = ["true", "7", "true", "7", "true", "7", "true", "50"];
    assert_prints(RECURSION, body, &expected);
}

#[test]
fn a_proved_measure_of_a_function_has_no_check() {
    let source = format!("import std.vec;\n{RECURSION}");
    let expected = ["b", "n", "n", "by", "xs.len() - from"];
    assert_eq!(proved(&source), expected);
}

#[test]
fn each_function_of_a_cycle_needs_a_measure() {
    assert_messages(
        "fn a(n: Int) -> Int decreases n { if n <= 0 { 0 } else { b(n - 1) } }
fn b(n: Int) -> Int { a(n) }
fn c(n: Int) -> Int decreases n { n }",
        &[
            "E4011 'b' needs a `decreases` clause: a call of it leads to 'a', which has one, and back | fn b(n: Int) -> Int { a(n) }",
            "E4011 the `decreases` clause of 'c' has no use: no call by name in it leads back to 'c' | n",
        ],
    );
}

#[test]
fn a_clause_at_a_wrong_place_is_an_error() {
    assert_messages(
        "fn a(n: Int) -> Int decreases n decreases n + 1 { if n <= 0 { 0 } else { a(n - 1) } }
async fn b(n: Int) -> Int decreases n { n }
fn c(n: Int) -> Int {
    for i in 0..n decreases n - i { i; }
    loop invariant true { break; }
    let mut x = Some(1);
    while let Some(y) = x decreases 1 { x = None(); }
    while n > 9 decreases n decreases n { }
    0
}
trait T { fn d(self) -> Int decreases 1; }",
        &[
            "E4011 there is more than one `decreases` clause | decreases n + 1",
            "E4011 an `async fn` has no `decreases` clause | decreases",
            "E4011 `for` has no `invariant` and no `decreases` clause | decreases",
            "E4011 `loop` has no `invariant` and no `decreases` clause | invariant",
            "E4011 `while let` has no `invariant` and no `decreases` clause | decreases",
            "E4011 there is more than one `decreases` clause | decreases n",
            "E4011 a method of a trait has no `decreases` clause | decreases",
        ],
    );
}

#[test]
fn a_measure_is_one_number() {
    let source =
        "fn f(n: Int, m: Int) -> Int decreases (n, m) { if n <= 0 { 0 } else { f(n - 1, m) } }
fn g(n: Int) -> Int { let mut i = n; while i > 0 decreases (i, 1) { i -= 1; } i }";
    assert_messages(
        source,
        &[
            "E4011 the measure after `decreases` must have type Int | (n, m)",
            "E4011 the measure after `decreases` must have type Int | (i, 1)",
        ],
    );
    for help in help_of(source, "E4011") {
        assert!(help.contains("a measure is one Int"), "{help}");
    }
}

#[test]
fn a_method_of_an_impl_can_have_a_measure() {
    let items =
        "trait Walk[T] { fn walk(self: T, n: Int) -> Int; fn stay(self: T, n: Int) -> Int; }
struct A { k: Int }
impl Walk[A] {
    fn walk(self: A, n: Int) -> Int decreases n { if n <= 0 { self.k } else { self.walk(n - 1) } }
    fn stay(self: A, n: Int) -> Int decreases n { if n == -1 { 0 } else { self.stay(next(n)) } }
}
fn next(n: Int) -> Int { if n == 3 { 3 } else { n - 1 } }";
    assert_outcomes(
        items,
        &[
            ("A { k: 5 }.walk(4)", "5"),
            ("A { k: 5 }.stay(2)", "0"),
            ("A { k: 5 }.stay(4)", "decreases failed in A::stay"),
        ],
    );
}

#[test]
fn a_clause_of_a_loop_only_reads() {
    assert_messages(
        "import std.io;
fn log(n: Int) -> Int effects { io } capabilities { io } { println_int(n); n }
fn a(n: Int) -> Int effects { io } capabilities { io } { let mut i = 0; while i < n decreases log(n - i) { i += 1; } i }
fn b(n: Int) -> Int { let mut i = 0; while i < n invariant ({ i += 1; true }) { i += 1; } i }
fn c(n: Int) -> Int { let mut i = 0; while i < n invariant i { i += 1; } i }
fn d(n: Int) -> Int { let mut i = n; while i > 0 decreases \"x\" { i -= 1; } i }
fn e(n: UInt) -> UInt decreases n { if n == 0 { 0 } else { e(n - 1) } }
fn f(n: Int) -> Int { let mut i = 0; while i < n invariant old(i) >= 0 { i += 1; } i }
fn g(n: Int) -> Int decreases result { if n <= 0 { 0 } else { g(n - 1) } }",
        &[
            "E2002 contracts must be pure; effectful call found | log(n - i)",
            "E2002 contracts must be pure: this changes 'i' | i += 1;",
            "E4012 the `invariant` of a loop must have type Bool | i",
            "E4011 the measure after `decreases` must have type Int | \"x\"",
            "E4011 the measure after `decreases` must have type Int | n",
            "E4010 `old` is only in an `ensures` clause | old",
            "E1208 unknown symbol 'result' | result",
        ],
    );
}

#[test]
fn a_total_function_can_have_a_loop_and_recursion_that_end() {
    let items = "
total fn gcd(a: Int, b: Int) -> Int decreases b {
    if b <= 0 { a } else { gcd(b, if a < 0 { 0 } else { a % b }) }
}
total fn count(n: Int) -> Int {
    let mut i = 0;
    while i < n invariant i >= 0 decreases n - i { i += 1; }
    i
}
total fn half(x: Int) -> Int { if x > 0 { x / 2 + 1 } else { x + 1 } }
total fn before(x: UInt) -> UInt { if x == 0 { x } else { x - 1 } }
total fn fib(n: Int) -> Int decreases n {
    if n < 2 { n } else { fib(n - 1).wrapping_add(fib(n - 2)) }
}";
    let body = "println_int(gcd(48, 18)); println_int(count(9)); println_int(half(9)); println_int(fib(12));";
    assert_prints(items, body, &["6", "9", "5", "144"]);
}

#[test]
fn a_total_function_needs_a_proof_for_each_clause() {
    // An error stops the ones that need a program without errors, so each has its own.
    let cases = [
        (
            "total fn f(n: Int) -> Int requires n < 9 { let mut i = 0; while i != n decreases n - i { i = 1; } i }",
            "E2014 total function 'f' may not terminate: the compiler could not prove that `n - i` is 0 or more and gets smaller in each pass | n - i",
        ),
        (
            "total fn f(n: Int, m: Int) -> Int { let mut i = 0; while i < n invariant m > 0 decreases n - i { i += 1; } i }",
            "E2015 total function 'f' may panic: the invariant `m > 0` is checked at run time and panics when it is false | m > 0",
        ),
        (
            "total fn f(n: Int) -> Int decreases n { if n == 0 || n < -9 { 0 } else { f(n - 1) } }",
            "E2014 total function 'f' may not terminate: the compiler could not prove that the measure `n` of this call of 'f' is smaller than `n`, which must be 0 or more | f(n - 1)",
        ),
        (
            "total fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n - 1) } }",
            "E2014 total function 'f' may not terminate: it calls itself ('f') without a termination measure | f(n - 1)",
        ),
        (
            "total fn f(n: Int) -> Int { while true { }; n }",
            "E2014 total function 'f' may not terminate: a `while` loop may run forever | while true { }",
        ),
        (
            "total fn f(a: Int, b: Int) -> Int { if b == 0 { 0 } else { a / b } }",
            "E2015 total function 'f' may panic: integer `/` overflows when the minimum value is divided by -1 | a / b",
        ),
        (
            "total fn f(x: Int32) -> Int32 { if x > 100 { x - 100 } else { 0 - x } }",
            "E2015 total function 'f' may panic: integer `-` can overflow 'Int32' | 0 - x",
        ),
    ];
    for (function, message) in cases {
        assert_messages(function, &[message]);
    }
}

/// A call that does not name its function says nothing about how a function ends.
#[test]
fn a_total_function_cannot_hide_a_call_of_itself() {
    let holder = "struct Holder { f: Fn(Int) -> Int }";
    let step = "trait Step[T] { fn step(self: T, n: Int) -> Int; }
struct A { k: Int }
impl Step[A] { fn step(self: A, n: Int) -> Int { go(self, n) } }";
    let cases = [
        (
            holder,
            "total fn go(h: Holder, n: Int) -> Int requires n >= 0 decreases n \
             { if n == 0 { 0 } else { (h.f)(n) } }",
        ),
        (
            holder,
            "total fn go(h: Holder, n: Int) -> Int { let g = h.f; g(n) }",
        ),
        ("", "total fn go(f: Fn(Int) -> Int, n: Int) -> Int { f(n) }"),
        (
            "trait Step { fn step(self: Self, n: Int) -> Int; }",
            "total fn go(s: dyn Step, n: Int) -> Int { s.step(n) }",
        ),
        (
            step,
            "total fn go[T: Step](s: T, n: Int) -> Int { s.step(n) }",
        ),
        (
            "",
            "total fn go(n: Int) -> Int { let f = |k: Int| -> Int { go(k) }; f(n) }",
        ),
        ("", "total fn go(n: Int) -> Int { let f = go; f(n) }"),
        (
            "import std.vec;",
            "total fn go(xs: Vec[Int], n: Int) -> Int { if xs.all(|x| go(xs, x) > 0) { 1 } else { 2 } }",
        ),
    ];
    for (items, function) in cases {
        let found = diagnostics(&format!("{items}\n{function}"), &[Severity::Error]);
        let is_refused = |it: &String| it.starts_with("E2013 ") || it.starts_with("E2014 ");
        assert!(found.iter().any(is_refused), "{function}: {found:#?}");
    }
    let source = "trait Step[T] { total fn step(self: T, n: Int) -> Int; }";
    let found = diagnostics(source, &[Severity::Error]);
    assert!(
        found.iter().any(|it| it.starts_with("E1371 ")),
        "{found:#?}"
    );
}

#[test]
fn a_formatted_program_keeps_its_clauses() {
    let source = "/// Counts.
fn count(n: Int) -> Int requires n >= 0 // first
    ensures result == old(n)
    decreases n // measure
{
    if n == 0 { 0 } else { 1 + count(n - 1) }
}
fn head(n: Int) -> Int {
    let mut i = 0;
    // before
    while i < n // the condition
        invariant i >= 0 // from zero
        invariant if i > 0 { true } else { i == 0 }
        invariant forall k in 0..i { k < n }
        decreases n - i // smaller
    {
        // first
        i += 1; // step
    }
    'a: while ({ i < n }) decreases match n { 0 => 0, _ => n - i } { i += 1; break 'a; }
    while exists k in 0..i { k == n } decreases n - i {}
    i
}
fn decreases(x: Int) -> Int { let decreases = x; decreases + 1 }
fn main() -> Int { count(3) + head(4) + decreases(1) - 9 }
";
    let expected = "/// Counts.
// first
// measure
fn count(n: Int) -> Int requires n >= 0 ensures result == old(n) decreases n {
    if n == 0 {
";
    let formatted = format_source(source, "main.liy").expect("format");
    assert!(formatted.starts_with(expected), "{formatted}");
    let head = "    } invariant forall k in 0..i { k < n } decreases n - i {\n        // first\n";
    assert!(formatted.contains(head), "{formatted}");
    let again = format_source(&formatted, "main.liy").expect("format again");
    assert_eq!(again, formatted);
    for comment in source.lines().filter_map(|line| line.split_once("// ")) {
        assert!(formatted.contains(comment.1), "{}: {formatted}", comment.1);
    }
    for text in [source, &formatted] {
        let output = aic(&["run"], text);
        assert!(output.status.success(), "{text}");
    }
}

/// The guard of a match arm made its structs without a look at their invariant.
#[test]
fn a_struct_in_a_match_guard_keeps_its_invariant() {
    let items = "struct Pos { n: Int } invariant n > 0
fn pick(x: Int, k: Int) -> Int { match x { 1 if (Pos { n: k }).n < 5 => 1, _ => 2 } }";
    assert_prints(items, "println_int(pick(1, 3));", &["1"]);
    assert_panics(items, &[("let _ = pick(1, -3);", "invariant", "Pos")]);
}

#[test]
fn a_trait_method_can_have_old_values_and_quantifiers() {
    // The trait is in another file, and the first `old` of each file has the same hidden
    // name.
    let dir = tempdir().expect("tempdir");
    let shape = "module tank.shape;
pub trait Tank[T] {
    fn left(self: T) -> Int;
    fn add(self: T, more: Int) -> Int
        requires more > 0
        ensures old(more) == more && result > more && old(self.left()) >= 0
        ensures forall i in 0..more { i < result };
    fn twice(self: T, n: Int) -> Int ensures result == old(n) + old(n) { n + n }
}
";
    let main = "module tank.main;
import std.io;
import tank.shape;
struct Large { n: Int }
impl Tank[Large] {
    fn left(self: Large) -> Int { self.n }
    fn add(self: Large, k: Int) -> Int ensures result == old(self.n) * 10 + old(k) { self.n * 10 + k }
}
struct Small { n: Int }
impl Tank[Small] {
    fn left(self: Small) -> Int { self.n }
    fn add(self: Small, k: Int) -> Int { k + self.n }
}
fn add_to[T: Tank](tank: T, n: Int) -> Int requires n > 0 { tank.add(n) }
fn main() -> Int effects { io } capabilities { io } {
    println_int(Large { n: 2 }.add(5));
    println_int(add_to(Large { n: 3 }, 5));
    println_int(Large { n: 3 }.twice(4));
    println_int(add_to(Small { n: 1 }, 5));
    println_int(add_to(Small { n: 0 }, 5));
    0
}
";
    let manifest = "[package]\nname = \"tank\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n";
    std::fs::create_dir(dir.path().join("src")).expect("src");
    let files = [
        ("liyana.toml", manifest),
        ("src/shape.liy", shape),
        ("src/main.liy", main),
    ];
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).expect("write file");
    }
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(dir.path().join("src/main.liy"))
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let numbers = stdout.lines().filter(|it| it.parse::<i64>().is_ok());
    let numbers = numbers.collect::<Vec<_>>();
    assert_eq!(numbers, ["25", "35", "8", "6"], "{stdout}{stderr}");
    assert!(
        stderr.contains("contract_violation{kind:ensures,owner:Small::add}"),
        "{stderr}"
    );
}

/// The clauses of the trait have the bound variables `i` and `x`, and the `impl` blocks
/// have parameters and locals with these names.
#[test]
fn a_clause_of_a_trait_keeps_its_own_names() {
    let items = "trait Tank<OF> {
    fn left(self: Self) -> Int;
    fn add(self: Self, more: Int, xs: Vec[Int]) -> Int
        requires forall x in xs { x > more }
        ensures old(more) + old(self.left()) <= result
        ensures forall i in 0..3 { i < more + 5 && result >= more - i }
            && exists x in 0..9 { x == more };
    fn twice(self: Self, more: Int, limit: Int) -> Int
        ensures forall i in 0..limit { i < more } && result == old(more + self.left()) * 2
    { (more + self.left()) * 2 }
}
struct Plain { n: Int }
impl Tank[Plain] {
    fn left(self: Plain) -> Int { self.n }
    fn add(self: Plain, i: Int, x: Vec[Int]) -> Int { i + self.n + x.len() }
}
struct Bad { n: Int }
impl Tank[Bad] {
    fn left(self: Bad) -> Int { self.n }
    fn add(self: Bad, x: Int, result: Vec[Int]) -> Int {
        let more = 100;
        if x == 4 { return x + self.n - 1; }
        x + self.n
    }
    fn twice(self: Bad, i: Int, more: Int) -> Int { if i == 6 { 0 } else { (i + self.n) * 2 } }
}";
    // A trait with a type parameter has no `dyn` values, and only such a trait is a bound.
    let ways = [("", "t: dyn Tank"), ("[Self]", "t: T")];
    for (of, param) in ways {
        let generics = if of.is_empty() { "" } else { "[T: Tank]" };
        let items = format!(
            "{}
fn add{generics}({param}, n: Int) -> Int requires n < 9 {{ t.add(n, [9]) }}
fn twice{generics}({param}, n: Int, limit: Int) -> Int {{ t.twice(n, limit) }}",
            items.replace("<OF>", of)
        );
        assert_outcomes(
            &items,
            &[
                ("Plain { n: 1 }.add(3, [4, 5])", "6"),
                ("add(Plain { n: 1 }, 3)", "5"),
                ("add(Bad { n: 1 }, 5)", "6"),
                ("Bad { n: 1 }.add(4, [9])", "ensures failed in Bad::add"),
                ("add(Bad { n: 1 }, 4)", "ensures failed in Bad::add"),
                (
                    "let xs = [9, 3, 1]; Plain { n: 1 }.add(3, xs)",
                    "requires failed in Plain::add for `x` = 3",
                ),
                // The default body, and one of an `impl`.
                ("Plain { n: 1 }.twice(4, 3)", "10"),
                ("twice(Plain { n: 1 }, 4, 3)", "10"),
                (
                    "twice(Plain { n: 1 }, 2, 5)",
                    "ensures failed in Tank::twice for `i` = 2",
                ),
                (
                    "Bad { n: 1 }.twice(2, 5)",
                    "ensures failed in Bad::twice for `i` = 2",
                ),
                ("twice(Bad { n: 1 }, 6, 3)", "ensures failed in Bad::twice"),
            ],
        );
    }
}

#[test]
fn an_old_value_in_a_trait_sees_a_change_of_self() {
    let items = "trait Tank[T] {
    fn left(self: T) -> Int;
    fn take(&mut self, n: Int) -> Int requires n > 0 ensures self.left() == old(self.left()) - n;
}
struct Tight { have: Int }
impl Tank[Tight] {
    fn left(self: Tight) -> Int { self.have }
    fn take(&mut self, n: Int) -> Int { self.have = self.have - n; n }
}
struct Leaky { have: Int }
impl Tank[Leaky] {
    fn left(self: Leaky) -> Int { self.have }
    fn take(&mut self, n: Int) -> Int { self.have = self.have - n - 1; n }
}
fn drain[T: Tank](tank: T, start: Int) -> Int {
    let mut tank = tank;
    let mut todo = start;
    while todo > 0 decreases todo { todo -= tank.take(1); };
    tank.left()
}";
    assert_prints(items, "println_int(drain(Tight { have: 9 }, 4));", &["5"]);
    assert_panics(
        items,
        &[(
            "println_int(drain(Leaky { have: 9 }, 4));",
            "ensures",
            "Leaky::take",
        )],
    );
}

#[test]
fn a_proof_uses_the_contract_of_a_trait_and_not_a_default_body() {
    let steps = "trait Step[T] {
    fn step(self: T, n: Int) -> Int requires n >= 0 ensures result > 0 ensures result <= 3;
    fn size(self: T) -> Int { 1 }
    fn slow(self: T) -> Int ensures result < 9 { 1 }
}
struct Zero { a: Int }
impl Step[Zero] {
    fn step(self: Zero, k: Int) -> Int { self.a }
    fn size(self: Zero) -> Int { 0 }
    fn slow(self: Zero) -> Int { 0 }
}
fn run[T: Step](t: T, start: Int) -> Int requires start < 100 {
    let mut i = start; let mut rounds = 0;
    while i > 0 decreases i + 3 { i -= t.step(i); rounds += 1; };
    rounds
}";
    let of_bodies = "
fn by_size[T: Step](t: T, start: Int) -> Int {
    let mut i = start; while i > 0 decreases i { i -= t.size(); }; i
}
fn by_slow[T: Step](t: T, start: Int) -> Int {
    let mut i = start; while i > 0 decreases i { i -= t.slow(); }; i
}";
    let items = format!("{steps}{of_bodies}");
    let found = proved(&items);
    assert!(found.contains(&"i + 3".to_string()), "{found:?}");
    assert!(!found.contains(&"i".to_string()), "{found:?}");
    assert_prints(&items, "println_int(run(Zero { a: 3 }, 5));", &["2"]);
    assert_panics(
        &items,
        &[
            (
                "println_int(by_size(Zero { a: 3 }, 5));",
                "decreases",
                "by_size",
            ),
            (
                "println_int(by_slow(Zero { a: 3 }, 5));",
                "decreases",
                "by_slow",
            ),
        ],
    );
}

#[test]
fn a_total_method_counts_on_the_clauses_of_its_trait() {
    let of_trait = "const LIMIT: Int = 100;
trait Down[T] {
    fn down(self: T, n: Int, i: Int) -> Int requires n > i && i >= 0;
    fn up(self: T, n: Int) -> Int requires n < LIMIT requires n >= 0;
}
struct S { have: Int }
impl Down[S] {
    total fn down(self: S, i: Int, n: Int) -> Int { i - n - 1 }
";
    let right = "    total fn up(self: S, k: Int) -> Int { let mut m = k; m += 1; m }\n}";
    assert_messages(&format!("{of_trait}{right}"), &[]);
    // The parameter is not the constant of the clause.
    let hidden = "    total fn up(self: S, LIMIT: Int) -> Int { let mut m = LIMIT; m += 1; m }\n}";
    let errors = diagnostics(&format!("{of_trait}{hidden}"), &[Severity::Error]);
    assert!(
        errors.iter().all(|it| it.starts_with("E2015 ")) && errors.len() == 1,
        "{errors:?}"
    );
    // Nor is it another argument of the same call.
    let of_trait = "const LIMIT: Int = 100;
fn second(a: Int, b: Int) -> Int { b }
trait Up[T] { fn up(self: T, n: Int) -> Int requires n < second(n, LIMIT); }
struct S { have: Int }
impl Up[S] {
";
    let hidden = "    total fn up(self: S, LIMIT: Int) -> Int { LIMIT + 900 }\n}";
    let errors = diagnostics(&format!("{of_trait}{hidden}"), &[Severity::Error]);
    assert!(
        errors.iter().all(|it| it.starts_with("E2015 ")) && errors.len() == 1,
        "{errors:?}"
    );
}

/// Functions and types with clauses that total functions have to fulfill.
const CHECKED: &str = "
const LIMIT: Int = 100;
type Port = Int where 1 <= self && self <= 65535;
newtype Percent = Int where 0 <= self && self <= 100;
struct Pos { n: Int } invariant n > 0
struct Both(Int, Int) invariant self.0 != self.1;
struct Pair[T] { value: T, n: Int } invariant n > 0
struct Preset { n: Int, m: Int = 0, k: Int = LIMIT + 1 } invariant n > 0 && m >= 0 && k > n
total fn half(n: Int) -> Int requires n > 1 { n / 2 }
total fn digit(n: Int) -> Int requires n >= 0 requires n < 10 { n }
total fn after(n: Int) -> Int requires n + 1 > 0 { 1 }
total fn small(x: Int) -> Int ensures result >= 2 && result <= 100 {
    if x < 2 { 2 } else if x > 100 { 100 } else { x }
}
impl Pos { total fn less(self, by: Int) -> Int requires by >= 0 && by <= 10 { by } }
trait Step[T] { fn step(self: T, n: Int) -> Int requires n >= 1 && n < LIMIT; }
struct S { have: Int }
impl Step[S] { total fn step(self: S, k: Int) -> Int { k + 1 } }
";

#[test]
fn a_total_function_can_do_what_it_proves_the_clauses_for() {
    let items = format!(
        "{CHECKED}
total fn down(n: Int) -> Int requires n >= 0 decreases n {{ if n == 0 {{ 0 }} else {{ down(n - 1) }} }}
total fn even(n: Int) -> Bool requires n >= 0 decreases n {{ if n == 0 {{ true }} else {{ odd(n - 1) }} }}
total fn odd(n: Int) -> Bool requires n >= 0 decreases n {{ if n == 0 {{ false }} else {{ even(n - 1) }} }}
total fn number() -> Int {{ if half(4) == 2 {{ digit(9) }} else {{ 0 }} }}
total fn on_a_way(n: Int) -> Int {{ if n > 3 {{ half(n) }} else {{ 0 }} }}
total fn after_return(n: Int) -> Int {{ if n < 0 || n >= 10 {{ return 0; }}; digit(n) }}
total fn from_caller(n: Int) -> Int requires n > 5 {{ half(n) }}
total fn on_each_way(n: Int) -> Int {{ half(match n {{ 7 => n, _ => LIMIT }}) }}
total fn promised(n: Int) -> Int {{ half(small(n)) }}
total fn pos(n: Int) -> Pos {{ if n > 0 {{ Pos {{ n: n }} }} else {{ Pos {{ n: 1 }} }} }}
total fn port(n: Int) -> Option[Port] {{ if n < 1 || n > 65535 {{ None }} else {{ Some(Port(n)) }} }}
total fn percent(n: Int) -> Percent {{ Percent(small(n)) }}
total fn both(a: Int, b: Int) -> Both {{ if a == b {{ Both(0, 1) }} else {{ Both(a, b) }} }}
total fn pair(n: Int) -> Pair[Bool] {{ Pair {{ value: true, n: small(n) }} }}
total fn preset(n: Int) -> Preset {{ if n > 0 && n < 50 {{ Preset {{ n: n }} }} else {{ Preset {{ n: 1, m: 3 }} }} }}
total fn of_method(p: Pos) -> Int {{ p.less(3) }}
total fn of_trait(s: S) -> Int {{ s.step(5) }}
total fn sum(n: Int) -> Int requires n >= 0 && n < LIMIT {{
    let mut i = 0; let mut s = 0;
    while i < n invariant i >= 0 decreases n - i {{ i += 1; s = s.saturating_add(half(i + 1)); }};
    for k in 0..n {{ s = s.saturating_add(half(k + 2)); }};
    s
}}"
    );
    assert_messages(&items, &[]);
    let body = "
println_str(f\"{down(5)} {even(4)} {number()} {on_a_way(9)} {on_a_way(1)} {after_return(4)}\");
println_str(f\"{after_return(10)} {from_caller(6)} {on_each_way(1)} {promised(-5)} {pos(-3).n}\");
println_str(f\"{port(80).is_some()} {port(0).is_some()} {percent(200).0} {both(3, 3).1} {pair(0).n}\");
println_str(f\"{preset(7).k} {preset(70).m} {of_method(pos(1))} {of_trait(S { have: 1 })} {sum(4)}\");";
    let expected = [
        "0 true 9 4 0 4",
        "0 3 50 1 1",
        "true false 100 1 2",
        "101 3 3 6 12",
    ];
    assert_prints(&items, body, &expected);
}

#[test]
fn a_total_function_needs_a_proof_for_the_clauses_of_others() {
    let cases = [
        ("Int { half(n) }", "'half' requires `n > 1`", "half(n)"),
        ("Int { half(1) }", "'half' requires `n > 1`", "half(1)"),
        (
            "Int { if n > 0 { half(n) } else { 0 } }",
            "'half' requires `n > 1`",
            "half(n)",
        ),
        (
            "Int { let mut k = 5; k = n; half(k) }",
            "'half' requires `n > 1`",
            "half(k)",
        ),
        (
            "Int { half(if n > 5 { n } else { 1 }) }",
            "'half' requires `n > 1`",
            "half(if n > 5 { n } else { 1 })",
        ),
        // Only one of the two clauses is true.
        (
            "Int { if n >= 0 { digit(n) } else { 0 } }",
            "'digit' requires `(n >= 0) && (n < 10)`",
            "digit(n)",
        ),
        // The clause itself can overflow.
        (
            "Int { after(if n > 1 { n } else { 1 }) }",
            "'after' requires `(n + 1) > 0`",
            "after(if n > 1 { n } else { 1 })",
        ),
        // The type of the argument is `Int`, so the `UInt8` says nothing about it.
        (
            "Int { let small: UInt8 = 0; digit((if n == 3 { small } else { n })) }",
            "'digit' requires `(n >= 0) && (n < 10)`",
            "digit((if n == 3 { small } else { n }))",
        ),
        (
            "Pos { Pos { n: n } }",
            "a value of 'Pos' has to fulfill `n > 0`",
            "Pos { n: n }",
        ),
        (
            "Port { Port(n) }",
            "a value of 'Port' has to fulfill `(1 <= self) && (self <= 65535)`",
            "Port(n)",
        ),
        (
            "Both { Both(n, 4) }",
            "a value of 'Both' has to fulfill `self.0 != self.1`",
            "Both(n, 4)",
        ),
        (
            "Pair[Int] { Pair { value: 5, n: n } }",
            "a value of 'Pair' has to fulfill `n > 0`",
            "Pair { value: 5, n: n }",
        ),
        // The value of `k` is 101 without a value in the program.
        (
            "Preset { if n > 0 { Preset { n: n } } else { Preset { n: 1 } } }",
            "a value of 'Preset' has to fulfill `((n > 0) && (m >= 0)) && (k > n)`",
            "Preset { n: n }",
        ),
        (
            "Int { Pos { n: 1 }.less(n) }",
            "'Pos::less' requires `(by >= 0) && (by <= 10)`",
            "Pos { n: 1 }.less(n)",
        ),
        (
            "Int { S { have: 1 }.step(n) }",
            "'S::step' requires `(n >= 1) && (n < LIMIT)`",
            "S { have: 1 }.step(n)",
        ),
    ];
    for (rest, message, text) in cases {
        let source = format!("{CHECKED}total fn f(n: Int) -> {rest}");
        let expected = format!(
            "E2015 total function 'f' may panic: {message}, and the compiler cannot prove this \
             here | {text}"
        );
        assert_messages(&source, &[&expected]);
    }
    let recursion = "total fn f(n: Int) -> Int requires n >= 0 decreases n {
    if n == 0 { 0 } else { f(n - 2) }
}";
    let expected = "E2015 total function 'f' may panic: 'f' requires `n >= 0`, and the compiler \
                    cannot prove this here | f(n - 2)";
    assert_messages(recursion, &[expected]);
}

/// Functions with integers from patterns.
const FROM_PATTERNS: &str = "
type Port = Int where 1 <= self && self <= 65535;
struct Has { n: Option[Int] }
enum Of { One(Int), Two(Int, UInt8), Named { a: Int }, Other }
total fn half(n: Int) -> Int requires n >= 0 { n / 2 }
";

#[test]
fn a_proof_knows_the_conditions_of_a_name_from_a_pattern() {
    let items = format!(
        "{FROM_PATTERNS}
total fn guard(n: Option[Int]) -> Int {{ match n {{ Some(x) if x >= 0 => half(x), _ => 0 }} }}
total fn in_arm(n: Option[Int]) -> Int {{
    match n {{ Some(x) => {{ if x < 0 {{ 0 }} else {{ half(x) }} }}, None => 0 }}
}}
total fn of_type(n: Option[UInt8]) -> Int {{ match n {{ Some(x) => half(x), None => 0 }} }}
total fn variants(e: Of) -> Int {{
    match e {{
        One(x) if x > 3 => half(x), Two(_, b) => half(b), Named {{ a: y }} if y > 0 => half(y),
        _ => 0,
    }}
}}
total fn whole(n: Option[Int]) -> Int {{
    match n {{ Some(x @ 1..=5) => half(x), Some(x @ 7) => half(x), _ => 0 }}
}}
total fn if_let(n: Option[Int]) -> Int {{
    if let Some(x) = n {{ if x > 2 {{ half(x) }} else {{ 0 }} }} else {{ 1 }}
}}
total fn port(n: Option[Int]) -> Option[Port] {{
    match n {{ Some(x) if x > 0 && x < 100 => Some(Port(x)), _ => None }}
}}
total fn field(h: Has) -> Int {{ match h.n {{ Some(x) if x >= 0 => half(x), _ => 0 }} }}
total fn either(n: Result[Int, Int]) -> Int {{
    match n {{ Ok(x) | Err(x) => if x >= 0 {{ half(x) }} else {{ 0 }} }}
}}
total fn inner(n: Option[Option[Int]]) -> Int {{
    match n {{ Some(Some(x)) if x >= 0 => half(x), _ => 0 }}
}}"
    );
    assert_messages(&items, &[]);
    let body = "
println_str(f\"{guard(Some(9))} {guard(Some(-9))} {in_arm(Some(8))} {of_type(Some(255))}\");
println_str(f\"{variants(One(8))} {variants(Two(1, 9))} {variants(Named { a: 7 })}\");
println_str(f\"{whole(Some(5))} {whole(Some(7))} {if_let(Some(6))} {port(Some(50)).is_some()}\");
println_str(f\"{field(Has { n: Some(4) })} {either(Err(12))} {inner(Some(Some(6)))}\");";
    assert_prints(&items, body, &["4 0 4 127", "4 4 3", "2 3 3 true", "2 6 3"]);
}

#[test]
fn a_name_from_a_pattern_can_have_any_value() {
    let bodies = [
        "match n { Some(x) => half(x), None => 0 }",
        "match n { Some(x) if x > -2 => half(x), _ => 0 }",
        "match n { Some(x) if x > 0 => 1, Some(x) => half(x), None => 0 }",
        "match n { Some(x @ -1..=5) => half(x), _ => 0 }",
        "match n { Some(x @ (1 | -1)) => half(x), _ => 0 }",
        // Another pattern of the `|` can be the one that fits.
        "match r { Ok(x @ 1..=5) | Err(x) => half(x), _ => 0 }",
        "match r { Err(x) | Ok(x @ 1..=5) => half(x), _ => 0 }",
        // The two names `x` have different values.
        "match (n, r) { (Some(x), Ok(y)) if y > 0 => half(x), _ => 0 }",
        "{ if let Some(x) = n { if x > 0 { return match Some(-5) { Some(x) => half(x), None => 0 }; }; }; 0 }",
    ];
    for body in bodies {
        let source = format!(
            "{FROM_PATTERNS}total fn f(n: Option[Int], r: Result[Int, Int]) -> Int {{ {body} }}"
        );
        let expected = "E2015 total function 'f' may panic: 'half' requires `n >= 0`, and the \
                        compiler cannot prove this here | half(x)";
        assert_messages(&source, &[expected]);
    }
}
