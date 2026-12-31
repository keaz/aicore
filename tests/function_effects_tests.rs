//! Effects in function types, `Fn(Int) -> Int effects { io }`, and effect variables,
//! `fn apply[effect E](..)`: which function value fits where, what a call of one
//! needs, and what the errors and their fixes say.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::diagnostics::Diagnostic;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};
use support::library::formatter::format_source;

const PRELUDE: &str = "import std.concurrent;
import std.fs;
import std.io;
import std.panic;
import std.vec;
type Hook = Fn(Int) -> Int effects { io };
struct Button { on_click: Hook, count: Int }
struct Holder[T] { item: T }
enum Action[T] { Run(T), Named { f: T }, Nothing }
enum Fixed { Go(Hook), Stop }
fn plain(x: Int) -> Int { x }
fn shout(x: Int) -> Int effects { io } capabilities { io } { print_int(x); x }
fn pure_only(f: Fn(Int) -> Int) -> Int { f(1) }
fn apply[effect E](x: Int, f: Fn(Int) -> Int effects { E }) -> Int effects { E } { f(x) }
fn main() -> Int { 0 }
";

fn write_program(source: &str) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write program");
    (dir, file)
}

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let (_dir, file) = write_program(source);
    let front = run_on_compiler_stack("function effects", move || run_frontend(&file));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

/// The errors of a program with the lines `code` after [`PRELUDE`].
fn errors(code: &str) -> Vec<String> {
    let found = diagnostics(&format!("{PRELUDE}{code}\n")).into_iter();
    found
        .filter(Diagnostic::is_error)
        .map(|it| format!("{} {}", it.code, it.message))
        .collect()
}

/// Each line is a program of its own with the codes before the `:`.
fn assert_codes(lines: &str) {
    for line in lines.lines().map(str::trim).filter(|it| !it.is_empty()) {
        let (codes, code) = line.split_once(": ").expect("codes before the program");
        let found = errors(code);
        let mut found_codes: Vec<_> = found.iter().map(|it| &it[..5]).collect();
        found_codes.sort_unstable();
        found_codes.dedup();
        let expected: Vec<_> = codes.split(' ').filter(|it| *it != "ok").collect();
        assert_eq!(found_codes, expected, "{code}: {found:#?}");
    }
}

fn aic(args: &[&str], file: &Path) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).arg(file).output().expect("run aic")
}

#[test]
fn a_function_value_has_the_effects_of_its_type() {
    assert_codes(
        "ok: fn f() -> Int { pure_only(plain) + pure_only(|x| x + 1) }
        E2016: fn f() -> Int capabilities { io } { pure_only(shout) }
        E2016: fn f() -> Int capabilities { io } { pure_only(|x| { print_int(x); x }) }
        E2016: fn f() -> Int capabilities { io } { let g: Fn(Int) -> Int = shout; 1 }
        E2016: fn f() -> Int capabilities { io } { let mut g = plain; g = shout; 1 }
        E2016: fn f() -> Fn(Int) -> Int capabilities { io } { shout }
        E2016: fn f(c: Bool) -> Fn(Int) -> Int capabilities { io } { if c { return shout; }; plain }
        E2016: struct Quiet { run: Fn(Int) -> Int } fn f() -> Quiet capabilities { io } { Quiet { run: shout } }
        E2016: enum Quiet { Run(Fn(Int) -> Int) } fn f() -> Quiet capabilities { io } { Run(shout) }
        E2016: fn f() -> Int capabilities { io } { let g = |x: Int| -> Fn(Int) -> Int { |y: Int| { print_int(y); x + y } }; 1 }
        E2016: fn f() -> Int { pure_only(|x| { panic(\"no\"); x }) }
        E2016: fn f() -> Int { pure_only(|x| loop {}) }
        E1351: trait Name[T] { fn n(self: T) -> Int; } impl Name[Fn() -> Int] { fn n(self: Fn() -> Int) -> Int { 1 } } impl Name[Fn() -> Int effects { io }] { fn n(self: Fn() -> Int effects { io }) -> Int { 2 } }",
    );
}

#[test]
fn the_effects_count_where_the_value_is_called() {
    assert_codes(
        "ok: fn f() -> Hook capabilities { io } { |x| { print_int(x); x } }
        ok: fn f() -> Int capabilities { io } { let g = |x: Int| { print_int(x); x }; 1 }
        E2009: fn f() -> Hook { |x| { print_int(x); x } }
        E2001 E2009: fn f() -> Int { let g = |x: Int| { print_int(x); x }; g(1) }
        E2001: fn f(b: Button) -> Int { let g = b.on_click; g(b.count) }
        E2001: fn f(b: Button) -> Int { b.on_click(b.count) }
        E2001: fn f(hooks: Vec[Hook]) -> Int { hooks[0](1) }
        E2001 E2009: fn f() -> Int { let g = |x: Int| { |y: Int| { print_int(y); x + y } }; g(1)(2) }
        ok: fn f(g: Hook) -> Int effects { io } { g(1) }
        ok: fn f(g: Fn(Int) -> Bool, x: Int) -> Int requires g(x) { x }
        E2001 E2002: fn f(g: Fn(Int) -> Bool effects { io }, x: Int) -> Int requires g(x) { x }
        E2013: total fn f(g: Fn(Int) -> Int) -> Int { g(1) }",
    );
}

#[test]
fn a_conversion_and_a_derived_trait_run_no_method_with_effects() {
    let traits = "struct Low { n: Int }
struct High { n: Int }
trait Make[T] { fn made[effect E](n: Int, f: Fn(Int) -> Int effects { E }) -> Int effects { E }; }
impl Make[Low] { fn made[effect X](n: Int, f: Fn(Int) -> Int effects { X }) -> Int effects { X } { f(n) } }
";
    for (expected, code) in [
        ("E1108", "#[derive(Debug)] struct All { low: Low } impl Debug[Low] { fn debug(self: Low) -> String effects { io } capabilities { io } { print_int(self.n); \"low\" } }"),
        ("E1108", "impl IntoError[Low, High] { fn into_error(self: Low) -> High effects { io } capabilities { io } { print_int(self.n); High { n: 1 } } }"),
        ("", "fn f[T: Make]() -> Int { T::made(1, |x| x + 1) + Low::made(2, plain) }"),
        ("E2001 E2009", "fn f[T: Make]() -> Int { T::made(1, shout) }"),
        ("E2001 E2009", "fn f() -> Int { Low::made(1, shout) }"),
    ] {
        let source = format!("import std.traits;\n{PRELUDE}{traits}{code}\n");
        let found = diagnostics(&source).into_iter().filter(Diagnostic::is_error);
        let mut codes: Vec<_> = found.map(|it| it.code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.join(" "), expected, "{code}");
    }
}

#[test]
fn fewer_effects_fit_for_a_value_but_not_inside_of_a_type() {
    assert_codes(
        "ok: fn f() -> Hook { plain }
        ok: fn f() -> Button { Button { on_click: |x| x, count: 1 } }
        ok: fn f() -> Option[Hook] { Some(|x| x) }
        ok: fn f() -> Option[Option[Hook]] { Some(Some(plain)) }
        ok: fn f() -> Holder[Hook] { Holder { item: plain } }
        ok: fn f() -> Action[Hook] { Run(plain) }
        ok: fn f() -> Action[Hook] { Named { f: plain } }
        ok: fn f() -> Fixed { Go(plain) }
        ok: fn f() -> (Hook, Int) { (plain, 1) }
        ok: fn f() -> Vec[Hook] capabilities { io } { [plain, |x| x + 1, shout] }
        ok: fn f() -> Result[Vec[Hook], Int] { Ok([plain]) }
        ok: fn f(c: Bool) -> Option[Hook] { if c { Some(plain) } else { None } }
        ok: fn f(c: Int) -> Hook capabilities { io } { match c { 0 => plain, 1 => |x| x, _ => shout } }
        ok: fn g(h: Ref[Hook]) -> Int { 1 } fn f() -> Int { g(&plain) }
        E2016: fn f(v: Vec[Fn(Int) -> Int]) -> Vec[Hook] { v }
        E2016: fn f(v: Vec[Hook]) -> Vec[Fn(Int) -> Int] { v }
        E2016: fn f(c: Bool) -> Int capabilities { io } { let v = if c { Some(plain) } else { Some(shout) }; 1 }
        E2016: fn g(h: Fn(Fn() -> Int) -> Int) -> Int { 1 } fn f(h: Fn(Fn() -> Int effects { io }) -> Int) -> Int { g(h) }
        E2016: fn g(h: Fn() -> Hook) -> Int { 1 } fn f(h: Fn() -> Fn(Int) -> Int) -> Int { g(h) }",
    );
    // The paths of a branch have all effects together.
    assert_codes(
        "E2001 E2009: fn f(c: Bool) -> Int { let g = if c { plain } else { shout }; g(1) }
        E2001 E2009: fn f() -> Int { let fs = [plain, shout]; fs[0](1) }",
    );
}

#[test]
fn an_effect_variable_has_the_effects_of_the_arguments() {
    let functions = "fn both[effect E](a: Option[Fn() -> Int effects { E }], b: Option[Fn() -> Int effects { E }]) -> Int { 1 }
        fn compose[A, B, C, effect E, effect F](f: Fn(A) -> B effects { E }, g: Fn(B) -> C effects { F }) -> (Fn(A) -> C effects { E, F }) { |x| g(f(x)) }
        fn repeat[effect E](n: Int, f: Fn(Int) -> Int effects { E }) -> Int effects { E } { if n == 0 { 0 } else { f(n) + repeat(n - 1, f) } }
        trait Source[T] { fn each[effect E](self: T, f: Fn(Int) -> Int effects { E }) -> Int effects { E }; }
        impl Source[Int] { fn each[effect X](self: Int, f: Fn(Int) -> Int effects { X }) -> Int effects { X } { f(self) } }
        fn all_of[S: Source, effect E](s: S, f: Fn(Int) -> Int effects { E }) -> Int effects { E } { s.each(f) }";
    let functions = functions.replace('\n', " ");
    let programs = "ok: fn f() -> Int { apply(1, plain) + apply(2, |x| x) + repeat(3, plain) }
        E2001 E2009: fn f() -> Int { apply(1, shout) }
        E2001 E2009: fn f() -> Int { repeat(1, shout) }
        ok: fn f() -> Int { compose(plain, |x| x > 1)(1); 1 }
        E2001 E2009: fn f() -> Int { compose(shout, |x| x > 1)(1); 1 }
        ok: fn f() -> Int capabilities { io } { let g = compose(shout, plain); 1 }
        ok: fn f() -> Int { all_of(1, plain) + 2.each(|x| x) }
        E2001 E2009: fn f() -> Int { all_of(1, shout) }
        E2001 E2009: fn f() -> Int { 2.each(shout) }
        E2001: fn f[effect E](g: Fn() -> Int effects { E }) -> Int { g() }
        ok: fn f[effect E](g: Fn() -> Int effects { E }) -> (Fn() -> Int effects { E }) { || g() }
        E2017: fn f(a: Option[Fn() -> Int effects { io }], b: Option[Fn() -> Int]) -> Int { both(a, b) }
        ok: fn f(a: Option[Fn() -> Int effects { io }]) -> Int { both(a, a) + both(a, Some(|| 1)) }
        E2017: fn f(a: Option[Fn() -> Int]) -> Int capabilities { io } { both(a, Some(|| shout(1))) }
        ok: fn f(v: Vec[Int]) -> Int { vec.fold_vec(v, 0, |a, b| a + b) }
        E2001 E2009: fn f(v: Vec[Int]) -> Int { vec.fold_vec(v, 0, |a, b| { print_int(b); a + b }) }
        E2001 E2009: fn f(o: Option[Int]) -> Int { o.unwrap_or_else(|| shout(1)) }
        ok: fn f() -> Bool { panic.catch(|| { panic(\"no\"); 1 }).is_ok() }
        E2001 E2009: fn f() -> Bool { panic.catch(|| { print_int(1); 1 }).is_ok() }
        ok: fn f() -> Bool effects { concurrency } capabilities { concurrency } { try_spawn(|| { panic(\"no\"); 1 }).is_ok() }
        E2001 E2009: fn f() -> Bool effects { concurrency } capabilities { concurrency } { try_spawn(|| shout(1)).is_ok() }
        E1282: fn f() -> Int { let g = apply; 1 }
        E1108: impl Source[Bool] { fn each(self: Bool, f: Fn(Int) -> Int) -> Int { f(1) } }
        E1108: impl Source[Bool] { fn each[effect X](self: Bool, f: Fn(Int) -> Int effects { X }) -> Int effects { X, io } capabilities { io } { print_int(1); f(1) } }";
    let programs: Vec<_> = programs
        .lines()
        .map(|line| line.replacen(": ", &format!(": {functions} "), 1))
        .collect();
    assert_codes(&programs.join("\n"));
}

#[test]
fn effect_variables_have_their_places() {
    assert_codes(
        "E2019: fn f() -> Int { let g = |x: Int| -> Int effects { io } { x }; 1 }
        E2019: struct S[effect E] { f: Fn() -> Int }
        E2019: trait T[effect E] { fn f(self: Self) -> Int; }
        E2019: type F[effect E] = Fn() -> Int;
        E2019: fn f[effect E](g: Fn() -> Int effects { E }) -> Int effects { E } capabilities { E } { g() }
        E2020: fn f[effect E](x: Int) -> Int effects { E } { x }
        E2022: fn f[effect io](g: Fn() -> Int effects { io }) -> Int effects { io } { g() }
        E2003: fn f(g: Fn() -> Int effects { nothing }) -> Int { 1 }
        E2004: fn f(g: Fn() -> Int effects { io, io }) -> Int { 1 }
        ok: fn f[effect](x: effect) -> effect { x }",
    );
    // A clause after the return type is the one of the function.
    let maker =
        "fn make() -> Fn(Int) -> Int effects { io } capabilities { io } { print_int(1); plain }
        fn use_it() -> Int { let g = make(); g(1) }";
    let found = errors(maker);
    let has = |text: &str| assert!(found.iter().any(|it| it.contains(text)), "{found:#?}");
    has("calling 'make' requires undeclared effects: io");
    assert!(
        !found.iter().any(|it| it.contains("calling 'g'")),
        "{found:#?}"
    );
}

#[test]
fn an_effect_mismatch_says_where_to_allow_the_effects() {
    let help = |code: &str| {
        let found = diagnostics(&format!("{PRELUDE}{code}\n"));
        let found = found.into_iter().find(|it| it.code == "E2016");
        found.unwrap_or_else(|| panic!("no E2016: {code}")).help
    };
    for (code, expected) in [
        (
            "fn f() -> Int { pure_only(shout) }",
            "allow the effects in the declaration of 'pure_only': `f: Fn(Int) -> Int effects { io }`",
        ),
        (
            "fn f() -> Fn(Int) -> Int { shout }",
            "allow the effects in the result: `fn f(..) -> (Fn(Int) -> Int effects { io })`; without the parentheses the clause would belong to 'f'",
        ),
        (
            "fn f() -> Int { let g = |x: Int| -> Fn(Int) -> Int { shout }; 1 }",
            "allow the effects in the result: `|..| -> (Fn(Int) -> Int effects { io })`",
        ),
        (
            "struct Quiet { run: Fn(Int) -> Int } fn f() -> Quiet { Quiet { run: shout } }",
            "allow the effects in the declaration of 'Quiet': `run: Fn(Int) -> Int effects { io }`",
        ),
        (
            "fn f(v: Vec[Fn(Int) -> Int]) -> Vec[Hook] { v }",
            "the effects inside of a type must be equal, because the value there is not converted",
        ),
    ] {
        let found = help(code);
        assert!(found.iter().any(|it| it == expected), "{code}: {found:#?}");
    }
}

#[test]
fn a_collection_decides_which_effects_its_functions_have() {
    // One error, at the function: the type of the collection stays as it is.
    let one_error = |code: &str| {
        let found = diagnostics(&format!(
            "import std.map;\nimport std.option;\n{PRELUDE}{code}\n"
        ));
        let mut found: Vec<_> = found.into_iter().filter(Diagnostic::is_error).collect();
        assert_eq!(found.len(), 1, "{code}: {found:#?}");
        found.remove(0)
    };
    for (code, message, ty) in [
        (
            "fn f() -> Int capabilities { io } { let mut v: Vec[Fn(Int) -> Int] = []; v = vec.push(v, shout); 0 }",
            "argument 2 to 'vec.push'",
            "'v' have the effects of its type: declare it as `Vec[Fn(Int) -> Int effects { io }]`",
        ),
        (
            "fn f(v: Vec[Fn(Int) -> Int]) -> Vec[Fn(Int) -> Int] capabilities { io } { v.push(shout) }",
            "argument 2 to 'vec.push'",
            "'v' have the effects of its type: declare it as `Vec[Fn(Int) -> Int effects { io }]`",
        ),
        (
            "fn f(m: Map[String, Fn(Int) -> Int]) -> Map[String, Fn(Int) -> Int] capabilities { io } { map.insert(m, \"a\", shout) }",
            "argument 3 to 'map.insert'",
            "'m' have the effects of its type: declare it as `Map[String, Fn(Int) -> Int effects { io }]`",
        ),
        (
            "struct Jobs { all: Vec[Fn(Int) -> Int] } fn f(j: Jobs) -> Jobs capabilities { io } { Jobs { all: j.all.push(shout) } }",
            "argument 2 to 'vec.push'",
            "'j.all' have the effects of its type: declare it as `Vec[Fn(Int) -> Int effects { io }]`",
        ),
        (
            "fn f(v: Vec[Option[Fn(Int) -> Int]]) -> Int capabilities { io } { v.push(Some(shout)).len }",
            "argument 2 to 'vec.push'",
            "'v' have the effects of its type: declare it as `Vec[Option[Fn(Int) -> Int effects { io }]]`",
        ),
        (
            "fn first[T](x: T, v: Vec[T]) -> T { x } fn f(v: Vec[Fn(Int) -> Int]) -> Int capabilities { io } { first(shout, v)(1) }",
            "argument 1 to 'first'",
            "'v' have the effects of its type: declare it as `Vec[Fn(Int) -> Int effects { io }]`",
        ),
        (
            "struct Pair[T] { all: Vec[T], one: T } fn f(v: Vec[Fn(Int) -> Int]) -> Int capabilities { io } { let p = Pair { one: shout, all: v }; 0 }",
            "field 'Pair.one'",
            "'v' have the effects of its type: declare it as `Vec[Fn(Int) -> Int effects { io }]`",
        ),
        (
            "enum Both[T] { Pair(Vec[T], T) } fn f(v: Vec[Fn(Int) -> Int]) -> Int capabilities { io } { let p = Pair(v, shout); 0 }",
            "variant 'Pair'",
            "'v' have the effects of its type: declare it as `Vec[Fn(Int) -> Int effects { io }]`",
        ),
    ] {
        let found = one_error(code);
        assert_eq!(found.code, "E2016", "{code}: {found:#?}");
        assert!(found.message.starts_with(message), "{code}: {found:#?}");
        let help = format!("all functions in {ty}");
        assert_eq!(found.help, [help], "{code}");
    }
    assert_codes(
        "ok: fn f(v: Vec[Hook]) -> Vec[Hook] { vec.push(vec.push(v, plain), |x| x) }
        ok: fn first[T](x: T, v: Vec[T]) -> T { x } fn f(v: Vec[Hook]) -> Hook { first(plain, v) }",
    );
}

#[test]
fn the_trait_decides_which_effects_the_functions_of_its_methods_have() {
    // `add` has a type parameter of its own, and `Item` is the one of the trait.
    let traits = "trait Sink[S, Item] { fn add[U](self: S, item: Item, more: U) -> S; }
        trait JobSink[S]: Sink[S, Fn(Int) -> Int];
        fn put[P: JobSink](sink: P) -> P";
    assert_eq!(
        errors(&format!("{traits} {{ sink.add(plain, 1) }}")),
        [""; 0]
    );
    let found = errors(&format!(
        "{traits} capabilities {{ io }} {{ sink.add(shout, 1) }}"
    ));
    let expected = "E2016 argument 1 to 'Sink::add' expected 'Fn(Int) -> Int', found 'Fn(Int) -> Int effects { io }'";
    assert_eq!(found, [expected]);
}

/// The methods that an `impl` inherits are generated calls, where all arguments have one
/// place in the file.
#[test]
fn a_default_body_can_take_functions_with_effects() {
    let (_dir, file) = write_program(
        "import std.io;
import std.vec;
trait Both[T] {
    fn one(self: T) -> Int;
    fn both[U, effect E, effect F](self: T, more: U, fs: Vec[Fn(Int) -> Int effects { E }], g: Fn(U) -> Int effects { F }) -> Int effects { E, F } {
        let mut sum = g(more) + self.one();
        for f in fs { sum += f(self.one()); };
        sum
    }
}
struct A { k: Int }
impl Both[A] { fn one(self: A) -> Int { self.k } }
fn quiet(a: A) -> Int { a.both(3, [|x: Int| -> Int { x }], |b: Int| -> Int { b }) }
fn main() -> Int effects { io } capabilities { io } {
    print_int(A { k: 4 }.both(true, [|x: Int| -> Int { x + 1 }], |b: Bool| -> Int { print_int(9); 1 }));
    print_int(A { k: 4 }.both(3, [|x: Int| -> Int { print_int(x); x + 1 }], |b: Int| -> Int { b }));
    print_int(quiet(A { k: 5 }));
    0
}
",
    );
    let output = aic(&["run"], &file);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "9\n10\n4\n12\n13\n"
    );
}

#[test]
fn a_function_with_effects_has_no_json_form() {
    let json = |code: &str| {
        let found = diagnostics(&format!("import std.json;\n{PRELUDE}{code}\n"));
        let found = found.into_iter().filter(Diagnostic::is_error);
        found.flat_map(|it| it.help).collect::<Vec<_>>()
    };
    assert_eq!(
        json("#[derive(Serialize)] struct Job { run: Hook }"),
        ["'Fn(Int) -> Int effects { io }' has no `Serialize`, because a function is code"]
    );
    assert_eq!(
        json("fn f(h: Hook) -> Bool { let text = json.encode(h); true }"),
        ["'Fn(Int) -> Int effects { io }' has no JSON form, because a function is code"]
    );
}

#[test]
fn fixes_write_the_effects_into_the_type_of_a_collection() {
    let source = "import std.fs;
import std.io;
import std.map;
import std.vec;
fn print() -> Int effects { io } capabilities { io } { print_int(1); 1 }
fn look() -> Int effects { fs } capabilities { fs } { if exists(\"x\") { 1 } else { 0 } }
fn quiet() -> Int { 1 }
fn main() -> Int effects { fs, io } capabilities { fs, io } {
    let mut jobs: Vec[Fn() -> Int] = [quiet];
    jobs = vec.push(jobs, print);
    jobs = jobs.push(look);
    let mut named: Map[String, Fn() -> Int] = map.new_map();
    named = map.insert(named, \"a\", print);
    let list: Vec[Fn() -> Int] = [quiet, print];
    let mut sum = 0;
    for job in jobs { sum += job(); }
    for job in list { sum += job(); }
    sum + map.size(named) - 5
}
";
    let (_dir, file) = write_program(source);
    let output = aic(&["diag", "apply-fixes"], &file);
    assert!(output.status.success(), "{output:?}");
    let fixed = std::fs::read_to_string(&file).expect("read the fixed program");
    for line in [
        "let mut jobs: Vec[Fn() -> Int effects { fs, io }] = [quiet];",
        "let mut named: Map[String, Fn() -> Int effects { io }] = map.new_map();",
        "let list: Vec[Fn() -> Int effects { io }] = [quiet, print];",
    ] {
        assert!(fixed.contains(line), "{line}: {fixed}");
    }
    let output = aic(&["run"], &file);
    assert!(output.status.success(), "{output:?}\n{fixed}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1\n1\n");
    // Another variable has the name too, so the place is not clear.
    let found = diagnostics(&format!(
        "{PRELUDE}fn f(all: Vec[Fn(Int) -> Int]) -> Int {{
            let g = |v: Vec[Fn(Int) -> Int]| vec.push(v, shout);
            let v: Vec[Fn(Int) -> Int] = [plain];
            g(all).len + v.len
        }}\n"
    ));
    let found: Vec<_> = found.iter().filter(|it| it.code == "E2016").collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].suggested_fixes.is_empty(), "{found:#?}");
}

#[test]
fn fixes_write_the_effects_into_the_type_and_then_into_the_clause() {
    let source = "import std.fs;
import std.io;
fn run(f: Fn() -> Int) -> Int { f() }
fn both() -> Int effects { fs, io } capabilities { fs, io } {
    let print: Fn() -> Int = || { print_int(1); 1 };
    let is_there = run(|| if exists(\"x\") { 1 } else { 0 });
    run(print) + is_there
}
fn main() -> Int { 0 }
";
    let (_dir, file) = write_program(source);
    for _ in 0..3 {
        let output = aic(&["diag", "apply-fixes"], &file);
        assert!(
            output.status.code().is_some_and(|code| code < 2),
            "{output:?}"
        );
    }
    let fixed = std::fs::read_to_string(&file).expect("read the fixed program");
    let run = "fn run(f: Fn() -> Int effects { fs, io }) -> Int effects { fs, io } { f() }";
    assert!(fixed.contains(run), "{fixed}");
    let print = "let print: Fn() -> Int effects { io } = ||";
    assert!(fixed.contains(print), "{fixed}");
    let output = aic(&["check"], &file);
    assert!(output.status.success(), "{output:?}\n{fixed}");
}

#[test]
fn a_function_named_like_one_of_std_needs_its_capability() {
    // `std.proc` has a `run`, and a closure type by an alias can be called.
    let found = errors("fn run(f: Hook) -> Int effects { io } { f(1) }");
    assert_eq!(found, [""; 0]);
    let found = errors("fn run(f: Hook) -> Int effects { io } { print_int(1); f(1) }");
    let expected =
        "E2009 function 'run' requires capability 'io' via call path run -> std.io::print_int";
    assert_eq!(found, [expected]);
}

#[test]
fn a_checked_program_with_effects_in_types_runs() {
    let program = "fn id[T](x: T) -> T { x }
fn first[T](v: Vec[T]) -> Option[T] { vec.get(v, 0) }
fn make(n: Int) -> Hook capabilities { io } { |x| { print_int(n + x); x } }
fn pick(c: Bool) -> Hook capabilities { io } { if c { plain } else { shout } }
fn compose[A, B, C, effect E, effect F](f: Fn(A) -> B effects { E }, g: Fn(B) -> C effects { F }) -> (Fn(A) -> C effects { E, F }) { |x| g(f(x)) }
fn click(b: Button) -> Int effects { io } { let act = b.on_click; act(b.count) }
fn try_main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let hooks: Vec[Hook] = [plain, shout, |x| x + 100];
    let mut total = 0;
    for hook in hooks { total = total + hook(3); };
    print_int(total);
    print_int(match first(hooks) { Some(hook) => hook(7), None => 0 });
    print_int(id(plain)(1) + id(shout)(5) + pick(true)(20));
    print_int(click(Button { on_click: plain, count: 4 }) + click(Button { on_click: shout, count: 6 }));
    print_int(compose(plain, make(1000))(3));
    let wide: Holder[Hook] = Holder { item: plain };
    let narrow: Holder[Fn(Int) -> Int] = Holder { item: plain };
    print_int((wide.item)(30) + (narrow.item)(3));
    let action: Action[Hook] = Run(plain);
    match action { Run(run) => print_int(run(50)), _ => () };
    print_int(panic.catch(|| { print_int(9); if total > 0 { panic(\"no\") }; 1 }).unwrap_or(-1));
    match try_spawn(|| shout(77) + 1) {
        Ok(task) => print_int(join(task).unwrap_or(-2)),
        Err(_) => print_int(-3),
    };
    0
}
";
    let source = format!("{PRELUDE}{program}")
        .replace("fn main() -> Int { 0 }", "")
        .replace("fn try_main()", "fn main()");
    let (_dir, file) = write_program(&source);
    let output = aic(&["run"], &file);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let printed: Vec<_> = stdout.split_whitespace().collect();
    let expected = "3 109 7 5 26 6 10 1003 3 33 50 9 -1 77 78";
    assert_eq!(printed.join(" "), expected, "{output:?}");
}

/// Traits with an associated type that is a function, for the lines of
/// [`an_associated_type_keeps_its_effects`].
const SOURCES: &str = "trait Source[S] { type Item; fn get(self: S) -> Self::Item; }
struct Quiet { n: Int }
struct Loud { act: Fn(Int) -> Int effects { io } }
fn loud(n: Int) -> Loud capabilities { io } { Loud { act: |x| { print_int(x + n); x + n } } }
impl Source[Quiet] {
    type Item = Fn(Int) -> Int;
    fn get(self: Quiet) -> Self::Item { let n = self.n; |x| x + n }
}
impl Source[Loud] {
    type Item = Fn(Int) -> Int effects { io };
    fn get(self: Loud) -> (Fn(Int) -> Int effects { io }) { self.act }
}
fn call_quiet[S: Source[Item = Fn(Int) -> Int]](s: S) -> Int { let f = s.get(); f(1) }
fn call_loud[S: Source[Item = Fn(Int) -> Int effects { io }]](s: S) -> Int effects { io } capabilities { io } {
    let f = s.get();
    f(1)
}
fn call_any[S: Source[Item = Fn(Int) -> T effects { E }], T, effect E](s: S) -> T effects { E } { let f = s.get(); f(1) }
fn hand_over[S: Source, T, effect E](s: S, g: Fn(S::Item) -> T effects { E }) -> T effects { E } { g(s.get()) }
fn item_of[S: Source](s: S) -> S::Item { s.get() }
fn both[S: Source[Item = Fn(Int) -> Int effects { E }], effect E](s: S, g: Fn(Fn(Int) -> Int effects { E }) -> Int) -> Int effects { E } { g(s.get()) }
trait Runner[R] { fn go[S: Source[Item = Fn(Int) -> Int effects { E }], effect E](self: R, s: S) -> Int effects { E }; }
impl Runner[Quiet] {
    fn go[S: Source[Item = Fn(Int) -> Int effects { E }], effect E](self: Quiet, s: S) -> Int effects { E } { let f = s.get(); f(self.n) }
}
";

#[test]
fn an_associated_type_keeps_its_effects() {
    for line in "ok: fn f() -> Int { call_quiet(Quiet { n: 1 }) + call_any(Quiet { n: 1 }) }
        E1348: fn f(l: Loud) -> Int { call_quiet(l) }
        E1348: fn f() -> Int effects { io } capabilities { io } { call_loud(Quiet { n: 1 }) }
        E2001: fn f(l: Loud) -> Int { let g = l.get(); g(1) }
        E2001: fn f(l: Loud) -> Int { let g = item_of(l); g(1) }
        E2001: fn f(l: Loud) -> Int { call_any(l) }
        ok: fn f(l: Loud) -> Int effects { io } { call_any(l) }
        ok: fn f() -> Int { hand_over(Quiet { n: 1 }, |g| g(1)) }
        E2001: fn f(l: Loud) -> Int { hand_over(l, |g| g(1)) }
        ok: fn f(l: Loud) -> Int { hand_over(l, |g| 1) }
        E2001: fn f[R: Runner](r: R, l: Loud) -> Int { r.go(Quiet { n: 1 }) + r.go(l) }
        ok: fn f[R: Runner](r: R) -> Int { r.go(Quiet { n: 1 }) }
        E2016: struct Late { act: Hook } impl Source[Late] { type Item = Fn(Int) -> Int; fn get(self: Late) -> Self::Item { self.act } }
        E1108: struct Late { n: Int } impl Source[Late] { type Item = Hook; fn get(self: Late) -> Fn(Int) -> Int { plain } }"
        .lines()
    {
        let (codes, code) = line.trim().split_once(": ").expect("codes");
        assert_codes(&format!("{codes}: {}{code}", SOURCES.replace('\n', " ")));
    }

    let of_impl = "struct Late { n: Int } impl Source[Late] { type Item = Fn(Int) -> Int; fn get(self: Late) -> Self::Item { shout } }";
    let found = diagnostics(&format!("{PRELUDE}{SOURCES}{of_impl}\n"));
    let help = found
        .iter()
        .find(|it| it.code == "E2016")
        .map(|it| &it.help[..]);
    let expected =
        "allow the effects in the associated type: `type Item = Fn(Int) -> Int effects { io };`";
    assert_eq!(help, Some(&[expected.to_string()][..]), "{found:#?}");

    let two_values = "fn f() -> Int { both(Quiet { n: 1 }, |g: Hook| 1) }";
    let found = errors(&format!("{SOURCES}{two_values}"));
    assert!(found.iter().any(|it| it.starts_with("E2017")), "{found:#?}");
    assert!(
        !found.iter().any(|it| it.starts_with("E1348")),
        "{found:#?}"
    );

    let program = "fn main() -> Int effects { io } capabilities { io } {
    print_int(call_quiet(Quiet { n: 10 }) + call_any(Quiet { n: 20 }));
    print_int(call_loud(loud(30)) + call_any(loud(40)));
    print_int(hand_over(loud(50), |g| g(1)) + item_of(loud(60))(1));
    print_int(Quiet { n: 5 }.go(loud(70)));
    0
}
";
    let source = format!("{PRELUDE}{SOURCES}{program}").replace("fn main() -> Int { 0 }", "");
    let (_dir, file) = write_program(&source);
    let output = aic(&["run"], &file);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let printed: Vec<_> = stdout.split_whitespace().collect();
    let expected = "32 31 41 72 51 61 112 75 75";
    assert_eq!(printed.join(" "), expected, "{output:?}");
}

#[test]
fn the_call_validator_fills_effect_variables() {
    let dir = tempdir().expect("tempdir");
    let package = "[package]\nname = \"calls\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), package).expect("write liyana.toml");
    std::fs::create_dir(dir.path().join("src")).expect("create src");
    std::fs::write(dir.path().join("src/main.liy"), PRELUDE).expect("write program");
    let mut command = Command::new(support::liyana());
    command
        .args(["validate-call", "apply", "--project"])
        .arg(dir.path());
    command.args(["--arg", "Int", "--arg", "Fn(Int) -> Int effects { io }"]);
    let output = command.output().expect("run aic");
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).expect("an answer");
    assert_eq!(answer["ok"], true, "{answer:#}");
    let resolved = &answer["resolved"];
    let signature = "fn apply(x: Int, f: Fn(Int) -> Int effects { io }) -> Int";
    assert_eq!(resolved["signature"], signature);
    assert_eq!(resolved["effects"], serde_json::json!(["io"]));
}

/// The tools show an effect variable with its name, and know that it is no capability.
#[test]
fn tools_know_effect_variables_and_drop_methods() {
    let source = "module app.main;
import std.io;
import std.vec;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease { id: Int }
impl Drop[Lease] { fn drop(self: Lease) -> () effects { io } capabilities { io } { print_int(self.id) } }
fn full[effect E](f: Fn(Int) -> Int effects { E }) -> Int effects { E } { f(1) }
fn lacks[effect E](f: Fn(Int) -> Int effects { E }) -> Int { f(1) }
fn pure_only(f: Fn(Int) -> Int) -> Int { f(1) }
fn quiet(id: Int) -> Int { let l = Lease { id: id }; l.id }
fn main() -> Int { 0 }
";
    let (dir, file) = write_program(source);
    let answer = |output: Output| -> serde_json::Value {
        serde_json::from_slice(&output.stdout).expect("an answer")
    };
    let found = answer(aic(&["suggest-effects"], &file));
    let found = found["suggestions"].as_array().expect("suggestions");
    let of = |name: &str| found.iter().find(|it| it["function"] == name);
    assert!(of("full").is_none(), "{found:#?}");
    let lacks = of("lacks").expect("a missing variable");
    assert_eq!(lacks["missing_effects"], serde_json::json!(["E"]));
    assert_eq!(lacks["missing_capabilities"], serde_json::json!([]));
    assert_eq!(lacks["reason"], serde_json::json!({"E": "lacks -> f"}));
    let quiet = of("quiet").expect("a missing effect");
    assert_eq!(quiet["missing_effects"], serde_json::json!(["io"]));
    assert_eq!(
        quiet["reason"],
        serde_json::json!({"io": "quiet -> Lease::drop"})
    );

    std::fs::write(
        dir.path().join("liyana.toml"),
        "[package]\nname = \"app\"\nmain = \"main.liy\"\n",
    )
    .expect("write liyana.toml");
    let found = answer(aic(
        &[
            "validate-call",
            "pure_only",
            "--arg",
            "Fn(Int) -> Int effects { io }",
            "--project",
        ],
        dir.path(),
    ));
    let error = &found["diagnostics"][0];
    assert_eq!(error["code"], "E2016", "{found:#}");
    let help = error["help"][0].as_str().expect("a help line");
    assert!(help.contains("f: Fn(Int) -> Int effects { io }"), "{help}");
}

/// `effects` in the type of a parameter is no clause of the function.
#[test]
fn a_spec_says_what_is_wrong_with_a_function_type() {
    let dir = tempdir().expect("tempdir");
    let package = "[package]\nname = \"app\"\nmain = \"main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), package).expect("write liyana.toml");
    std::fs::write(dir.path().join("main.liy"), "fn main() -> Int { 0 }\n").expect("write main");
    std::fs::create_dir(dir.path().join("specs")).expect("create specs");
    for (header, message) in [
        (
            "f[effect E](g: Fn(Int) -> Int effects { E }) -> Int",
            "function types are not supported in the parameter `g`",
        ),
        (
            "f(x: Int) -> (Fn() -> Int effects { io })",
            "function types are not supported in the return type",
        ),
        ("f(x: Int) -> Int effects { io }", "inside the spec body"),
    ] {
        let spec = format!("spec fn {header} {{\n    effects {{ io }}\n}}\n");
        std::fs::write(dir.path().join("specs/f.liy"), spec).expect("write the spec");
        let args = ["synthesize", "--from", "spec", "f", "--project"];
        let output = aic(&args, dir.path());
        assert!(!output.status.success(), "{header}");
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(text.contains(message), "{header}: {text}");
    }
}

#[test]
fn the_formatter_keeps_effects_and_parentheses() {
    let source = "fn compose[A, B, effect E, effect F](
    f: Fn(A) -> B effects { E },
    g: Fn(B) -> (Fn() -> Int effects { F }) effects { E },
) -> (Fn(A) -> Int effects { E, F }) {
    |x| g(f(x))()
}

fn make() -> Fn(Int) -> Int effects { io } capabilities { io } {
    |x| x
}
";
    let (program, errors) = support::library::parser::parse(source, "main.liy");
    assert!(errors.is_empty(), "{errors:#?}");
    let ir = liyana::ir_builder::build(&program.expect("a program"));
    assert_eq!(liyana::formatter::format_program(&ir), source);
    assert_eq!(format_source(source, "main.liy").expect("format"), source);
}

/// `cause` has one effect of its own and one of a function that it calls. Both errors have
/// the same complete clause as fix, because `liyana diag apply-fixes` takes no fix when two
/// of them write different texts to one place.
#[test]
fn the_errors_of_one_function_have_one_fix() {
    let source = "import std.fs;
import std.io;
fn reads() -> Bool effects { fs } capabilities { fs } { exists(\"a\") }
fn middle() -> Bool { reads() }
fn cause() -> () { print_int(1); if middle() { print_int(2) }; }
fn main() -> Int { cause(); 0 }
";
    let found = diagnostics(source);
    let of_cause = |it: &&Diagnostic| it.is_error() && it.message.contains("'cause'");
    let fixes = |code: &str| {
        let errors = found.iter().filter(of_cause).filter(|it| it.code == code);
        let fixes = errors.flat_map(|it| &it.suggested_fixes);
        let fixes = fixes.map(|it| (it.start, it.end, it.replacement.clone()));
        fixes.collect::<Vec<_>>()
    };
    let (direct, behind) = (fixes("E2001"), fixes("E2005"));
    assert!(!direct.is_empty() && !behind.is_empty(), "{found:#?}");
    assert!(direct.iter().all(|fix| behind.contains(fix)), "{found:#?}");

    let (folder, file) = write_program(source);
    let fixed = Command::new(support::liyana())
        .args(["diag", "apply-fixes", "main.liy"])
        .current_dir(folder.path())
        .output()
        .expect("run aic");
    assert!(fixed.status.success(), "{fixed:?}");
    let text = std::fs::read_to_string(&file).expect("read the program");
    let clause = "fn cause() -> () effects { fs, io } capabilities { fs, io } {";
    assert!(text.contains(clause), "{text}");
    assert_eq!(
        diagnostics(&text).iter().filter(|it| it.is_error()).count(),
        0
    );
}
