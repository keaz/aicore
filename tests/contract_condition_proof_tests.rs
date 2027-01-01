//! Compares what the compiler proves with the conditions of types with real runs
//! (VERIFY-T8, #494).
//!
//! A value of `type Port = Int where 1 <= self && self <= 100` fulfills the condition at
//! each time, so the verifiers count on it: `Port(p - 1)` below `if p > 1` has no check at
//! run time, `100 / p` has no guard, and a `total` function can have both. A wrong proof
//! gives a wrong value without an error. The test makes random functions from a fixed
//! seed. Each of them is in one program two times:
//!
//! - `real` has the types with conditions.
//! - `plain` has only `Int`. Functions of the test check what a condition says.
//!
//! Both run with the same arguments, and must end in the same way.

mod support;

use support::library::driver::run_frontend;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::process::Command;

use liyana::contracts::check_with_solver;
use tempfile::tempdir;

const CASES: usize = 300;

/// A type with a condition. Its text has `x` for the value.
struct Type {
    name: &'static str,
    base: &'static str,
    condition: &'static str,
    is_newtype: bool,
    /// Values that fulfill the condition.
    values: &'static str,
    /// A value of the type, which each path can use.
    first: &'static str,
}

const TYPES: [Type; 7] = [
    Type {
        name: "Port",
        base: "Int",
        condition: "1 <= x && x <= 100",
        is_newtype: false,
        values: "1, 2, 3, 50, 99, 100",
        first: "1",
    },
    Type {
        name: "Low",
        base: "Int",
        condition: "x >= 1",
        is_newtype: false,
        values: "1, 2, 7, 9223372036854775807",
        first: "2",
    },
    Type {
        name: "NonZero",
        base: "Int",
        condition: "x != 0",
        is_newtype: false,
        values: "-9223372036854775807, -2, -1, 1, 2, 100",
        first: "-1",
    },
    Type {
        name: "Far",
        base: "Int",
        condition: "x < -1 || x > 2",
        is_newtype: false,
        values: "-9223372036854775807, -3, -2, 3, 4, 101",
        first: "3",
    },
    Type {
        name: "Even",
        base: "Int",
        condition: "x % 2 == 0",
        is_newtype: false,
        values: "-4, -2, 0, 2, 100, 9223372036854775806",
        first: "0",
    },
    Type {
        name: "Percent",
        base: "Int",
        condition: "0 <= x && x <= 100",
        is_newtype: true,
        values: "0, 1, 2, 50, 99, 100",
        first: "0",
    },
    Type {
        name: "Small",
        base: "Int8",
        condition: "x >= -3i8 && x <= 3i8",
        is_newtype: false,
        values: "-3i8, -1i8, 0i8, 1i8, 2i8, 3i8",
        first: "3i8",
    },
];
const PORT: usize = 0;
const SMALL: usize = 6;

const PRELUDE: &str = r#"
import std.io;
import std.option;
import std.panic;
import std.string;
import std.vec;

fn end(result: Result[Int, PanicInfo]) -> String {
    match result { Ok(n) => f"= {n}", Err(info) => kind(info.message) }
}
fn kind(message: String) -> String {
    for name in ["kind:invariant", "kind:requires", "kind:ensures"] {
        if string.contains(message, name) { return name; };
    };
    message
}
fn fail(message: String) -> Int effects { io, panic } capabilities { io } { panic(message); 0 }
"#;

const EFFECTS: &str = "effects { io, panic } capabilities { io }";

/// What the functions use.
const SHARED: &str = "
struct Range { lo: Int, hi: Int } invariant lo <= hi
struct PlainRange { lo: Int, hi: Int }
total fn need(x: Int) -> Int requires x >= 1 && x <= 50 { x }
total fn half(p: Port) -> Int requires p >= 2 { p / 2 }
total fn less(p: Percent) -> Percent { if p.0 > 0 { Percent(p.0 - 1) } else { p } }
fn plain_Range(lo: Int, hi: Int) -> PlainRange effects { io, panic } capabilities { io } { if lo > hi { fail(\"kind:invariant\"); }; PlainRange { lo: lo, hi: hi } }
fn plain_need(x: Int) -> Int effects { io, panic } capabilities { io } { if x < 1 || x > 50 { fail(\"kind:requires\"); }; x }
fn plain_half(p: Int) -> Int effects { io, panic } capabilities { io } { if p < 2 { fail(\"kind:requires\"); }; p / 2 }
fn plain_less(p: Int) -> Int { if p > 0 { p - 1 } else { p } }
";

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    fn pick<'t>(&mut self, texts: &[&'t str]) -> &'t str {
        texts[self.below(texts.len())]
    }
}

#[derive(Clone)]
struct Local {
    name: String,
    /// Its place in `TYPES`, or `None` for an `Int`.
    ty: Option<usize>,
    is_mutable: bool,
}

struct Case {
    name: String,
    params: [usize; 2],
    /// The type of the result.
    ty: Option<usize>,
    ensures: Option<String>,
    body: String,
}

struct Source<'r> {
    random: &'r mut Random,
    locals: Vec<Local>,
    names: usize,
    /// How many more parts an expression or a block can have.
    room: usize,
}

impl Source<'_> {
    fn new_name(&mut self) -> String {
        // The name of a parameter again hides it.
        if self.random.below(12) == 0 {
            let name = self.random.pick(&["a", "b"]).to_string();
            let fields = format!("{name}.");
            (self.locals).retain(|it| it.name != name && !it.name.starts_with(&fields));
            return name;
        }
        self.names += 1;
        format!("v{}", self.names)
    }

    fn add(&mut self, name: String, ty: Option<usize>, is_mutable: bool) {
        self.locals.push(Local {
            name,
            ty,
            is_mutable,
        });
    }

    fn literal(&mut self) -> String {
        let texts = [
            "0", "1", "1", "2", "3", "-1", "-2", "5", "50", "99", "100", "101",
        ];
        self.random.pick(&texts).to_string()
    }

    /// A name or a field as an `Int`.
    fn place(&mut self) -> String {
        let local = self.locals[self.random.below(self.locals.len())].clone();
        read(&local)
    }

    fn number(&mut self) -> String {
        self.room = self.room.saturating_sub(1);
        match self.random.below(if self.room == 0 { 9 } else { 11 }) {
            0 | 1 => self.place(),
            2 => self.literal(),
            3 => format!("{} + {}", self.place(), self.literal()),
            4 => format!("{} - {}", self.place(), self.random.below(3)),
            5 => format!("{} - {}", self.place(), self.place()),
            6 => format!("100 / {}", self.place()),
            7 => format!("{} / {}", self.place(), 2 + self.random.below(2)),
            8 => format!("{} % {}", self.place(), 2 + self.random.below(2)),
            9 => format!("{} * {}", self.place(), self.place()),
            _ => {
                let condition = self.condition();
                let (a, b) = (self.number(), self.number());
                format!("(if {condition} {{ {a} }} else {{ {b} }})")
            }
        }
    }

    fn condition(&mut self) -> String {
        let place = self.place();
        let op = self.random.pick(&["<", "<=", ">", ">=", "==", "!=", ">"]);
        match self.random.below(8) {
            0 => format!("{place} {op} {}", self.place()),
            1 => format!("{place} % 2 == 0"),
            2 => format!("{place} > 1 && {place} <= {}", self.literal()),
            3 => format!("{place} < 2 || {} {op} {}", self.place(), self.literal()),
            _ => format!("{place} {op} {}", self.literal()),
        }
    }

    /// A value of the type `ty`.
    fn value(&mut self, ty: usize) -> String {
        self.room = self.room.saturating_sub(1);
        let own = self.locals.iter().filter(|local| local.ty == Some(ty));
        let own = own.cloned().collect::<Vec<_>>();
        let first = format!("@{}({})", TYPES[ty].name, TYPES[ty].first);
        let same = match own.is_empty() {
            true => first.clone(),
            false => own[self.random.below(own.len())].name.clone(),
        };
        if ty == SMALL {
            let one = self.random.pick(&["1i8", "0i8", "2i8"]);
            return match self.random.below(5) {
                0 if !own.is_empty() => format!("@Small({same} - {one})"),
                1 if !own.is_empty() => {
                    format!("if {same} > -3i8 {{ @Small({same} - {one}) }} else {{ {same} }}")
                }
                2 if !own.is_empty() => format!("@Small({same} * {same} / 3i8)"),
                _ => same,
            };
        }
        let name = TYPES[ty].name;
        match self.random.below(if self.room == 0 { 5 } else { 10 }) {
            0 => first,
            1 => format!("@{name}({})", self.number()),
            2..=4 => same,
            5 | 6 => {
                let place = self.place();
                let condition = TYPES[ty].condition.replace('x', &place);
                format!("if {condition} {{ @{name}({place}) }} else {{ {same} }}")
            }
            7 if ty == PORT => {
                let other = self.random.pick(&["> 1", "!= 1", ">= 1", "> 2"]);
                let place = match own.is_empty() {
                    true => self.place(),
                    false => same.clone(),
                };
                format!("if {place} {other} {{ @{name}({place} - 1) }} else {{ {same} }}")
            }
            _ => {
                let condition = self.condition();
                let (a, b) = (self.value(ty), self.value(ty));
                format!("if {condition} {{ {a} }} else {{ {b} }}")
            }
        }
    }

    fn block(&mut self, statements: usize) -> String {
        let locals = self.locals.clone();
        let text = (0..statements).map(|_| self.statement());
        let text = text.collect::<Vec<_>>().join(" ");
        self.locals = locals;
        text
    }

    fn statement(&mut self) -> String {
        self.room = self.room.saturating_sub(1);
        let ty = self.random.below(TYPES.len());
        let name = TYPES[ty].name;
        let mutable = self.locals.iter().filter(|local| local.is_mutable);
        let mutable = mutable.cloned().collect::<Vec<_>>();
        let some = match mutable.is_empty() {
            true => None,
            false => Some(mutable[self.random.below(mutable.len())].clone()),
        };
        let kind = self.random.below(if self.room == 0 { 8 } else { 14 });
        match (kind, some) {
            (0, _) => {
                let value = self.number();
                let new = self.new_name();
                self.add(new.clone(), None, false);
                format!("let {new}: Int = {value};")
            }
            (1..=3, Some(Local { name, ty, .. })) => {
                let value = match ty {
                    Some(ty) => self.value(ty),
                    None => self.number(),
                };
                format!("{name} = {value};")
            }
            (
                4,
                Some(Local {
                    name, ty: Some(ty), ..
                }),
            ) => {
                let value = self.value(ty);
                let type_name = TYPES[ty].name;
                self.names += 1;
                let new = format!("v{}", self.names);
                format!("let {new}: @:{type_name}@; = {value}; let _ = @change_{type_name}(&mut {name}, {new});")
            }
            (5, _) => {
                let value = self.value(PORT);
                let other = self.number();
                let new = self.new_name();
                self.add(format!("{new}.port"), Some(PORT), true);
                self.add(format!("{new}.other"), None, true);
                format!("let mut {new} = @Config {{ port: {value}, other: {other} }};")
            }
            (6, _) => {
                let (lo, hi) = (self.number(), self.number());
                let new = self.new_name();
                self.add(format!("{new}.lo"), None, false);
                self.add(format!("{new}.hi"), None, false);
                match self.random.below(3) {
                    0 => format!("let {new} = @Range({lo}@, {hi}@|;"),
                    _ => format!("let x{new}: Int = {lo}; let y{new}: Int = {hi}; let {new} = if x{new} <= y{new} {{ @Range(x{new}@, y{new}@| }} else {{ @Range(y{new}@, x{new}@| }};"),
                }
            }
            (7, _) => {
                let value = match self.random.below(2) {
                    0 => format!("@need({})", self.number()),
                    _ => format!("@half({})", self.value(PORT)),
                };
                let new = self.new_name();
                self.add(new.clone(), None, false);
                format!("let {new}: Int = {value};")
            }
            (8 | 9, _) => {
                let condition = self.condition();
                let (a, b) = (self.block(2), self.block(1));
                format!("if {condition} {{ {a} }} else {{ {b} }};")
            }
            (10, _) => {
                self.names += 1;
                let index = format!("i{}", self.names);
                let locals = self.locals.clone();
                self.add(index.clone(), None, false);
                let body = self.block(2);
                self.locals = locals;
                format!("for {index} in 0..3 {{ {body} }};")
            }
            (11, _) => {
                let (option, other) = (self.value(ty), self.value(ty));
                let condition = self.condition();
                let new = self.new_name();
                self.add(new.clone(), Some(ty), false);
                let value = match self.random.below(2) {
                    0 => format!("o{new}.unwrap_or(z{new})"),
                    _ => format!("match o{new} {{ Some(x) => x, None => z{new} }}"),
                };
                format!("let z{new}: @:{name}@; = {other}; let o{new}: Option[@:{name}@;] = if {condition} {{ Some({option}) }} else {{ None }}; let {new}: @:{name}@; = {value};")
            }
            (12, _) => {
                let ports = self.locals.iter().filter(|it| it.ty == Some(PORT));
                let ports = ports.cloned().collect::<Vec<_>>();
                let Some(port) = ports.first() else {
                    return self.statement();
                };
                let port = &port.name;
                let (one, two, other) = (self.number(), self.value(PORT), self.number());
                let new = self.new_name();
                let other_new = self.new_name();
                self.add(new.clone(), None, false);
                self.add(other_new.clone(), Some(PORT), false);
                format!("let w{new}: Int = match {port} {{ 1 => {one}, 2 | 3 => {port} - 2, _ => {other} }}; let x{new}: @:Port@; = match {port} {{ 1 => {two}, _ => @Port({port} - 1) }}; let {new}: Int = w{new}; let {other_new}: @:Port@; = x{new};")
            }
            _ => {
                let value = self.value(ty);
                let new = self.new_name();
                self.add(new.clone(), Some(ty), true);
                format!("let mut {new}: @:{name}@; = {value};")
            }
        }
    }
}

/// `local` as an `Int`.
fn read(local: &Local) -> String {
    match local.ty.map(|ty| &TYPES[ty]) {
        Some(ty) if ty.base != "Int" => format!("({} as Int)", local.name),
        Some(ty) if ty.is_newtype => format!("{}@.", local.name),
        _ => local.name.clone(),
    }
}

fn random_case(random: &mut Random, index: usize) -> Case {
    let params = [random.below(TYPES.len()), random.below(TYPES.len())];
    let mut source = Source {
        random,
        locals: Vec::new(),
        names: 0,
        room: 10,
    };
    source.add("a".to_string(), Some(params[0]), false);
    source.add("b".to_string(), Some(params[1]), false);
    source.add("c".to_string(), None, false);
    let count = 2 + source.random.below(4);
    let mut body = (0..count).map(|_| source.statement()).collect::<Vec<_>>();
    source.room = 2;
    let ty = match source.random.below(3) {
        0 => Some(source.random.below(TYPES.len())),
        _ => None,
    };
    let result = match ty {
        Some(ty) => source.value(ty),
        // All values say something.
        None => {
            let last = source.locals.iter().rev().take(4).map(read);
            let last = last.collect::<Vec<_>>();
            let mut sum = "0".to_string();
            for (number, value) in last.iter().enumerate() {
                body.push(format!("let r{number}: Int = {value};"));
                sum = format!("r{number}.wrapping_add({sum}.wrapping_mul(3))");
            }
            sum.replace("0.wrapping_mul(3)", "0")
        }
    };
    body.push(result);
    let ensures = (source.random.below(2) == 0).then(|| {
        let result = read(&Local {
            name: "result".to_string(),
            ty,
            is_mutable: false,
        });
        let op = source.random.pick(&[">=", ">", "<=", "!=", ">="]);
        let limit = source.random.pick(&["0", "1", "-3", "2", "100", "-1"]);
        format!("{result} {op} {limit}")
    });
    Case {
        name: format!("f{index}"),
        params,
        ty,
        ensures,
        body: body.join(" "),
    }
}

/// `text` with the parts of one of the versions.
///
/// - `@T(x)` is the constructor of `T`, or a function that checks the condition.
/// - `@Range(x@, y@|` is a literal of a struct with an invariant.
/// - `@:T@;` is the type, or what it stands on, and `x@.` the value inside of a newtype.
/// - Any other `@name` is `name` or `plain_name`.
fn version(text: &str, is_real: bool) -> String {
    let mut text = text.to_string();
    for Type { name, base, .. } in &TYPES {
        let ty = if is_real { name } else { base };
        text = text.replace(&format!("@:{name}@;"), ty);
    }
    let parts = match is_real {
        true => [
            ("@Range(", "Range { lo: "),
            ("@,", ", hi:"),
            ("@|", " }"),
            ("@.", ".0"),
            ("@", ""),
        ],
        false => [
            ("@Config", "PlainConfig"),
            ("@,", ","),
            ("@|", ")"),
            ("@.", ""),
            ("@", "plain_"),
        ],
    };
    for (part, new) in parts {
        text = text.replace(part, new);
    }
    text
}

/// The types, and the functions that both versions call.
fn declarations() -> String {
    let mut text = String::new();
    for ty in &TYPES {
        let Type {
            name,
            base,
            condition,
            values,
            ..
        } = ty;
        let declared = condition.replace('x', "self");
        match ty.is_newtype {
            true => writeln!(text, "newtype {name} = pub {base} where {declared};"),
            false => writeln!(text, "type {name} = {base} where {declared};"),
        }
        .unwrap();
        writeln!(
            text,
            "fn plain_{name}(x: {base}) -> {base} {EFFECTS} {{ if {condition} {{ x }} else {{ fail(\"kind:invariant\"); x }} }}
fn values_{name}() -> Vec[{base}] {{ [{values}] }}"
        )
        .unwrap();
        let change = format!(
            "total fn @change_{name}(p: RefMut[@:{name}@;], x: @:{name}@;) -> Int {{ *p = x; 1 }}\n"
        );
        text += &(version(&change, true) + &version(&change, false));
    }
    let config = "struct @Config { port: @:Port@;, other: Int }\n";
    text + &version(config, true) + &version(config, false) + SHARED
}

impl Case {
    /// One version of the function, without the clause.
    fn function(&self, is_real: bool, words: &str) -> String {
        let [a, b] = self.params.map(|ty| TYPES[ty].name);
        let result = self
            .ty
            .map_or("Int".to_string(), |ty| format!("@:{}@;", TYPES[ty].name));
        let ensures = match (&self.ensures, is_real) {
            (Some(ensures), true) => format!(" ensures {ensures}"),
            (None, true) => String::new(),
            (_, false) => format!(" {EFFECTS}"),
        };
        let text = format!(
            "{words}fn @{}(a: @:{a}@;, b: @:{b}@;, c: Int) -> {result}{ensures} {{ {} }}\n",
            self.name, self.body
        );
        version(&text, is_real)
    }

    /// Runs both versions with all arguments and prints how they ended.
    fn runs(&self) -> String {
        let name = &self.name;
        let [a, b] = self.params.map(|ty| TYPES[ty].name);
        let result = Local {
            name: "result".to_string(),
            ty: self.ty,
            is_mutable: false,
        };
        let result = format!("(({}) as Int)", read(&result));
        let ensures = self.ensures.as_deref().unwrap_or("true");
        let plain = format!(
            "let result = @{name}(a, b, c); if !({ensures}) {{ fail(\"kind:ensures\"); }}; {result}"
        );
        let real = format!("let result = {name}({a}(a), {b}(b), c); {result}");
        let (plain, real) = (version(&plain, false), version(&real, true));
        format!(
            r#"
fn all_{name}() -> () {EFFECTS} {{
    for a in values_{a}() {{ for b in values_{b}() {{ for c in [-1, 0, 1, 2, 100] {{
        let plain = end(panic.catch(|| -> Int {{ {plain} }}));
        let real = end(panic.catch(|| -> Int {{ {real} }}));
        println_str(f"{name}|{{a as Int}}, {{b as Int}}, {{c}}|{{plain}}|{{real}}");
    }}; }}; }};
}}
"#
        )
    }
}

/// What the compiler says about each function, by its name.
struct Verdicts {
    /// The code and the message, with the text at that place.
    messages: BTreeMap<String, Vec<(String, String, String)>>,
}

impl Verdicts {
    fn of(cases: &[&Case], words: &str, with_solver: bool) -> Self {
        let functions = cases.iter().map(|case| case.function(true, words));
        let source = format!(
            "{PRELUDE}{}{}fn main() -> Int {{ 0 }}\n",
            declarations(),
            functions.collect::<String>()
        );
        let dir = tempdir().expect("tempdir");
        let file = dir.path().join("conditions.liy");
        std::fs::write(&file, &source).expect("write source");
        let mut front = run_frontend(&file).expect("frontend");
        if with_solver {
            check_with_solver(&mut front);
        }
        let mut messages = BTreeMap::<String, Vec<_>>::new();
        for diagnostic in &front.diagnostics {
            let span = &diagnostic.spans[0];
            let line = source[..span.start].rfind('\n').map_or(0, |at| at + 1);
            let name = source[line..].split_once("fn ").unwrap_or_default().1;
            let name = name.split('(').next().unwrap_or_default().to_string();
            let text = source[span.start..span.end].to_string();
            let message = (diagnostic.code.clone(), diagnostic.message.clone(), text);
            messages.entry(name).or_default().push(message);
        }
        Self { messages }
    }

    fn about(&self, case: &Case) -> &[(String, String, String)] {
        self.messages.get(&case.name).map_or(&[], Vec::as_slice)
    }
}

/// How the runs of a function ended.
#[derive(Default)]
struct Runs {
    /// The arguments of the first run with each end of `plain`.
    ends: BTreeMap<String, String>,
}

impl Runs {
    /// The arguments of a run that ended with a panic, or with this one.
    fn panic(&self, kind: &str) -> Option<String> {
        let mut ends = self.ends.iter();
        let found = ends.find(|(end, _)| !end.starts_with('=') && end.contains(kind));
        found.map(|(end, arguments)| format!("({arguments}) ends with {end}"))
    }
}

/// Runs both versions of all functions, and finds the runs that differ.
fn runs(cases: &[&Case], wrong: &mut Vec<String>) -> BTreeMap<String, Runs> {
    let mut source = PRELUDE.to_string() + &declarations();
    for case in cases {
        source += &case.function(false, "");
        source += &case.function(true, "");
        source += &case.runs();
    }
    source += "fn main() -> Int effects { io, panic } capabilities { io } {\n";
    source.extend(cases.iter().map(|it| format!("    all_{}();\n", it.name)));
    source += "    0\n}\n";
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("runs.liy");
    std::fs::write(&file, &source).expect("write source");
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let errors = stdout.lines().filter(|line| line.starts_with("error"));
    let errors = errors.take(20).collect::<Vec<_>>().join("\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}\n{stderr}");
    let mut runs = BTreeMap::<String, Runs>::new();
    for line in stdout.lines() {
        let [name, arguments, plain, real] = line.split('|').collect::<Vec<_>>()[..] else {
            panic!("{line}");
        };
        let runs = runs.entry(name.to_string()).or_default();
        let ends = runs.ends.entry(plain.to_string());
        ends.or_insert_with(|| arguments.to_string());
        if plain != real {
            wrong.push(format!("{name}({arguments}) gives `{real}`, not `{plain}`"));
        }
    }
    runs
}

/// A clause that no value breaks (`E4018`) is proved too.
fn is_proof_code(code: &str) -> bool {
    matches!(code, "E4005" | "E4018")
}

fn check(with_solver: bool) -> BTreeMap<&'static str, usize> {
    let mut random = Random(0x494);
    let cases = (0..CASES).map(|index| random_case(&mut random, index));
    let cases = cases.collect::<Vec<_>>();
    let is_verdict = |code: &str| matches!(code, "E4001" | "E4002" | "E4006");
    let all = Verdicts::of(&cases.iter().collect::<Vec<_>>(), "", false);
    let good = cases.iter().filter(|case| {
        let mut errors = Vec::new();
        for (code, message, text) in all.about(case) {
            match code.as_str() {
                "E4003" | "E4005" | "E4018" => {}
                code if is_verdict(code) => errors.push(code),
                _ => panic!("{code} {message}: {text}\n{}", case.function(true, "")),
            }
        }
        errors.is_empty()
    });
    let good = good.collect::<Vec<_>>();
    let mut wrong = Vec::new();
    let runs = runs(&good, &mut wrong);
    let total = Verdicts::of(&good, "total ", false);
    let proofs = Verdicts::of(&good, "", with_solver);

    let mut counts = BTreeMap::new();
    let mut count = |what, number| *counts.entry(what).or_insert(0) += number;
    count("functions", good.len());
    for case in good {
        let runs = &runs[&case.name];
        let mut open = BTreeSet::new();
        for (code, message, _) in total.about(case) {
            if code.starts_with("E20") {
                open.insert(message.contains("has to fulfill"));
            }
        }
        let made = "kind:invariant";
        let is_total = open.is_empty();
        count("total", usize::from(is_total));
        let mut makers = TYPES.iter().map(|ty| format!("@{}(", ty.name));
        if !open.contains(&true) && makers.any(|maker| case.body.contains(&maker)) {
            count("proved values", 1);
            let failed = runs.panic(made);
            wrong.extend(failed.map(|run| format!("{} is proved, and {run}", case.name)));
        }
        if let Some(run) = runs.panic("").filter(|_| is_total) {
            wrong.push(format!("{} is total, and {run}", case.name));
        }
        count("wrong values", usize::from(runs.panic(made).is_some()));

        let about = proofs.about(case);
        let is_proof = |message: &str| match with_solver {
            true => message.contains("the solver proved it") || message.contains("discharged"),
            false => message.contains("discharged"),
        };
        for (code, message, text) in about {
            let is_ensures =
                Some(text) == case.ensures.as_ref().map(|it| version(it, true)).as_ref();
            if is_proof_code(code) && is_ensures {
                count("proved ensures", 1);
                let failed = runs.panic("kind:ensures");
                wrong.extend(failed.map(|run| format!("{} {message}, and {run}", case.name)));
            }
            count("solver", usize::from(with_solver && is_proof(message)));
        }
        if with_solver {
            // An open or broken clause of a call, or one of a value of a type.
            let mut open = BTreeSet::new();
            for (_, message, _) in about.iter().filter(|(code, ..)| !is_proof_code(code)) {
                let mut names = TYPES.iter().map(|ty| format!("'{}' requires", ty.name));
                let is_made = message.contains("condition")
                    || message.contains("invariant")
                    || names.any(|name| message.contains(&name));
                open.insert(if is_made { made } else { "kind:requires" });
            }
            for (word, kind) in [("condition", made), ("requires", "kind:requires")] {
                if open.contains(kind) {
                    continue;
                }
                count(word, 1);
                let failed = runs.panic(kind);
                wrong
                    .extend(failed.map(|run| format!("{} {word} is proved, and {run}", case.name)));
            }
        }
    }
    let text = |line: &String| {
        let name = line.split(['(', ' ']).next().unwrap();
        let case = cases.iter().find(|case| case.name == name).unwrap();
        format!("{line}\n    {}", case.function(true, ""))
    };
    let wrong = wrong.iter().take(10).map(text).collect::<Vec<_>>();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    println!("{counts:?}");
    counts
}

#[test]
fn what_a_condition_proves_is_true_in_each_run() {
    let counts = check(false);
    let enough = [("total", 20), ("proved values", 80), ("wrong values", 60)];
    assert!(
        enough.iter().all(|(what, least)| counts[what] >= *least),
        "{counts:?}"
    );
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn what_the_solver_proves_with_a_condition_is_true_in_each_run() {
    let counts = check(true);
    assert!(counts["solver"] >= 10, "{counts:?}");
}
