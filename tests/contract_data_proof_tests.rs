//! Compares what the solver says about contracts on structs, enums and calls with
//! real runs (VERIFY-T3, #489). It needs `z3`; `make solver-check` runs it.
//!
//! The solver removes no check at run time, so the program itself shows whether a
//! verdict is right. The test makes random functions from a fixed seed, asks the
//! solver about them, and calls each function with all pairs of some values:
//!
//! - A run that breaks a clause needs a finding of the solver about this clause that
//!   is not a proof.
//! - The arguments of an example must break the clause of the example.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::process::Command;

use liyana::contracts::check_with_solver;
use liyana::diagnostics::{Diagnostic, Severity};
use tempfile::tempdir;

mod support;

use support::library::driver::run_frontend;

const FUNCTIONS: usize = 160;

/// The types of the program and the functions that the random functions call. Each
/// clause here has an owner of its own, so a panic names the clause.
const PRELUDE: &str = r#"
import std.io;
import std.option;
import std.panic;
import std.result;
import std.vec;
struct Pt { x: Int, y: Int8 }
struct Acct { bal: Int, cap: Int } invariant bal <= cap
struct Owner { acct: Acct, id: Int8 } invariant id > 0
struct Jar { n: Int } invariant n < 5
struct Crate { jar: Jar, id: Int8 } invariant jar.n != 2 || id == 1
enum Shape { Dot, Circle(Int), Pair(Int, Int8), Move { x: Int, to: Pt } }
struct Wrap[T] { v: T, n: Int }
impl Acct {
    fn room(&self) -> Int { self.cap - self.bal }
    fn spent(self, k: Int) -> Int requires k <= self.cap { self.bal - k }
}
impl Jar {
    fn fill(&mut self, k: Int) -> Int requires k > -3 ensures result == self.n { self.n += k; self.n }
}
impl[T] Wrap[T] {
    fn count(&self) -> Int { self.n }
}
fn pos(x: Int) -> Int requires x >= 0 { x }
fn low(p: Pt) -> Int requires p.x < 5 { p.x }
fn tag(s: Shape) -> Int requires s != Shape::Dot {
    match s { Dot => 0, Circle(r) if r < 0 => 1, Circle(_) => 2, Pair(a, _) => a, Move { x, to: Pt { x: w, .. } } => x - w }
}
fn same_option(o: Option[Int]) -> Option[Int] { o }
fn same_result(r: Result[Int, Int8]) -> Result[Int, Int8] { r }
fn half(o: Option[Int]) -> Option[Int] { let v = o?; if v % 2 == 0 { Some(v / 2) } else { None } }
fn both(r: Result[Int, Int8]) -> Result[Int, Int8] { let v = r?; if v == 1 { return Err(4); } Ok(v + 1) }
fn slow(n: Int) -> Int requires n < 7 ensures result >= 0 { let mut s = 0; for i in 0..n { s += i; } s }
fn keep[T](v: T, n: Int) -> Wrap[T] requires n != 3 ensures result.n == n { Wrap { v: v, n: n } }
"#;

/// The clauses that a function above breaks itself: `Jar::fill` breaks the invariant.
const BROKEN_BEFORE: [&str; 1] = ["invariant Jar"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Type {
    Int,
    Int8,
    Bool,
    Pt,
    Acct,
    Owner,
    Jar,
    Crate,
    Shape,
    Option,
    Result,
    Tuple,
    Wrap,
}

const TYPES: [Type; 13] = [
    Type::Int,
    Type::Int8,
    Type::Bool,
    Type::Pt,
    Type::Acct,
    Type::Owner,
    Type::Jar,
    Type::Crate,
    Type::Shape,
    Type::Option,
    Type::Result,
    Type::Tuple,
    Type::Wrap,
];

impl Type {
    fn name(self) -> &'static str {
        match self {
            Type::Int => "Int",
            Type::Int8 => "Int8",
            Type::Bool => "Bool",
            Type::Pt => "Pt",
            Type::Acct => "Acct",
            Type::Owner => "Owner",
            Type::Jar => "Jar",
            Type::Crate => "Crate",
            Type::Shape => "Shape",
            Type::Option => "Option[Int]",
            Type::Result => "Result[Int, Int8]",
            Type::Tuple => "(Int, Bool)",
            Type::Wrap => "Wrap[Pt]",
        }
    }

    /// The parts of a struct or a tuple.
    fn fields(self) -> &'static [(&'static str, Type)] {
        match self {
            Type::Pt => &[("x", Type::Int), ("y", Type::Int8)],
            Type::Acct => &[("bal", Type::Int), ("cap", Type::Int)],
            Type::Owner => &[("acct", Type::Acct), ("id", Type::Int8)],
            Type::Jar => &[("n", Type::Int)],
            Type::Crate => &[("jar", Type::Jar), ("id", Type::Int8)],
            Type::Tuple => &[("0", Type::Int), ("1", Type::Bool)],
            Type::Wrap => &[("v", Type::Pt), ("n", Type::Int)],
            _ => &[],
        }
    }

    /// Values for the runs, which fulfill the invariants.
    fn values(self) -> &'static [&'static str] {
        match self {
            Type::Int => &["-9223372036854775808", "-3", "-1", "0", "1", "2", "3", "5"],
            Type::Int8 => &["-128", "-1", "0", "1", "2", "4", "127"],
            Type::Bool => &["true", "false"],
            Type::Pt => &[
                "Pt { x: 0, y: 0 }",
                "Pt { x: 4, y: -1 }",
                "Pt { x: 5, y: 1 }",
                "Pt { x: -2, y: 127 }",
            ],
            Type::Acct => &[
                "Acct { bal: 0, cap: 0 }",
                "Acct { bal: -4, cap: 2 }",
                "Acct { bal: 3, cap: 3 }",
                "Acct { bal: 1, cap: 9223372036854775807 }",
            ],
            Type::Owner => &[
                "Owner { acct: Acct { bal: 0, cap: 1 }, id: 1 }",
                "Owner { acct: Acct { bal: 2, cap: 2 }, id: 5 }",
                "Owner { acct: Acct { bal: -3, cap: 0 }, id: 2 }",
            ],
            Type::Jar => &[
                "Jar { n: 0 }",
                "Jar { n: 4 }",
                "Jar { n: 2 }",
                "Jar { n: -7 }",
            ],
            Type::Crate => &[
                "Crate { jar: Jar { n: 0 }, id: 0 }",
                "Crate { jar: Jar { n: 2 }, id: 1 }",
                "Crate { jar: Jar { n: 4 }, id: 3 }",
                "Crate { jar: Jar { n: -1 }, id: 1 }",
            ],
            Type::Shape => &[
                "Shape::Dot",
                "Shape::Circle(0)",
                "Shape::Circle(-2)",
                "Shape::Pair(1, 2)",
                "Shape::Pair(3, -1)",
                "Shape::Move { x: 1, to: Pt { x: 1, y: 0 } }",
                "Shape::Move { x: -5, to: Pt { x: 2, y: 3 } }",
            ],
            Type::Option => &["None", "Some(0)", "Some(2)", "Some(3)", "Some(-4)"],
            Type::Result => &["Ok(0)", "Ok(1)", "Ok(-2)", "Err(0)", "Err(4)", "Err(-1)"],
            Type::Tuple => &["(0, true)", "(0, false)", "(3, true)", "(-2, false)"],
            Type::Wrap => &[
                "Wrap { v: Pt { x: 0, y: 0 }, n: 0 }",
                "Wrap { v: Pt { x: 5, y: 2 }, n: 3 }",
                "Wrap { v: Pt { x: -1, y: -1 }, n: -2 }",
            ],
        }
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

/// `fn f(a: .., b: ..) -> .. requires .. ensures .. { .. }`.
struct Function {
    params: [Type; 2],
    text: String,
}

/// Random source text over the names in scope.
struct Source<'r> {
    random: &'r mut Random,
    /// The names and the parts of their values.
    places: Vec<(String, Type)>,
    /// How many names there are.
    names: usize,
    returns: Type,
}

impl Source<'_> {
    fn function(random: &mut Random, index: usize) -> Function {
        let ty = |random: &mut Random| TYPES[random.below(TYPES.len())];
        let params = [ty(random), ty(random)];
        let returns = match random.below(3) {
            0 => Type::Int,
            1 => params[0],
            _ => ty(random),
        };
        let mut source = Source {
            random,
            places: Vec::new(),
            names: 0,
            returns,
        };
        source.bind("a", params[0]);
        source.bind("b", params[1]);
        let requires = match source.random.below(3) {
            0 => format!("requires {} ", source.condition(1)),
            _ => String::new(),
        };
        let scope = source.places.len();
        let body = source.body(3);
        source.places.truncate(scope);
        source.bind("result", returns);
        let ensures = source.condition_about("result", returns);
        let [a, b] = params.map(Type::name);
        let returns = returns.name();
        let text = format!(
            "fn f{index}(a: {a}, b: {b}) -> {returns} {requires}ensures {ensures} {{ {body} }}"
        );
        Function { params, text }
    }

    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.random.below(of.len())]
    }

    fn bind(&mut self, name: &str, ty: Type) {
        self.places.push((name.to_string(), ty));
        for (field, ty) in ty.fields() {
            self.bind(&format!("{name}.{field}"), *ty);
        }
    }

    /// The places that no later name hides.
    fn visible(&self) -> Vec<(String, Type)> {
        let places = self.places.iter().enumerate();
        let visible = places.filter(|(index, (place, _))| {
            let root = place.split('.').next();
            let mut later = self.places[index + 1..].iter();
            !later.any(|(name, _)| Some(name.as_str()) == root)
        });
        visible.map(|(_, place)| place.clone()).collect()
    }

    /// A name for a `let`. It can hide a parameter.
    fn name_of_let(&mut self) -> String {
        match self.random.below(12) {
            0 => "a".to_string(),
            1 => "b".to_string(),
            _ => self.new_name(),
        }
    }

    fn new_name(&mut self) -> String {
        self.names += 1;
        format!("n{}", self.names)
    }

    /// Statements and a value of the type that the function returns.
    fn body(&mut self, statements: usize) -> String {
        let mut body = String::new();
        for _ in 0..self.random.below(statements + 1) {
            let statement = self.statement();
            body.push_str(&statement);
            body.push(' ');
        }
        let value = self.value(self.returns, 2);
        // `if a { } (b)` is a call.
        match body.is_empty() {
            true => value,
            false => format!("{body}return {value};"),
        }
    }

    fn statement(&mut self) -> String {
        match self.random.below(9) {
            0 => {
                let ty = self.one(&TYPES);
                let value = self.value(ty, 2);
                let name = self.name_of_let();
                self.bind(&name, ty);
                format!("let {name}: {} = {value};", ty.name())
            }
            1 => format!("let _ = pos({});", self.value(Type::Int, 1)),
            2 => format!("let _ = {};", self.call(Type::Int, 1)),
            3 => {
                let condition = self.condition(1);
                format!(
                    "if {condition} {{ return {}; }}",
                    self.value(self.returns, 1)
                )
            }
            4 if matches!(self.returns, Type::Option | Type::Result) => {
                let value = self.value(self.returns, 1);
                let name = self.name_of_let();
                self.bind(&name, Type::Int);
                let typed = match self.returns {
                    Type::Option => "same_option",
                    _ => "same_result",
                };
                format!("let {name} = {typed}({value})?;")
            }
            _ => self.changes(),
        }
    }

    /// A `mut` name and a change of one of its parts.
    fn changes(&mut self) -> String {
        let types = [
            Type::Pt,
            Type::Acct,
            Type::Owner,
            Type::Jar,
            Type::Crate,
            Type::Tuple,
        ];
        let ty = self.one(&types);
        let value = self.value(ty, 1);
        let name = self.name_of_let();
        let scope = self.places.len();
        self.bind(&name, ty);
        let parts = self.places[scope..].to_vec();
        let mut text = format!("let mut {name}: {} = {value};", ty.name());
        for _ in 0..=self.random.below(2) {
            let (part, ty) = parts[self.random.below(parts.len())].clone();
            let change = match (ty, self.random.below(3)) {
                (Type::Jar, 0) => format!("let _ = {part}.fill({});", self.value(Type::Int, 1)),
                (Type::Jar, 1) => {
                    format!("let _ = Jar::fill({part}, {});", self.value(Type::Int, 1))
                }
                (Type::Int | Type::Int8, 0) => {
                    let op = self.one(&["+=", "-=", "*="]);
                    format!("{part} {op} {};", self.value(ty, 0))
                }
                _ => format!("{part} = {};", self.value(ty, 1)),
            };
            let change = match self.random.below(4) {
                0 => format!("if {} {{ {change} }}", self.condition(0)),
                1 => format!("for _ in 0..2 {{ {change} }}"),
                _ => change,
            };
            write!(text, " {change}").unwrap();
        }
        text
    }

    fn value(&mut self, ty: Type, depth: usize) -> String {
        let places = self.visible().into_iter().filter(|(_, of)| *of == ty);
        let places = places.map(|(name, _)| name.clone()).collect::<Vec<_>>();
        let has_place = !places.is_empty();
        if depth == 0 {
            return match has_place && self.random.below(3) > 0 {
                true => places[self.random.below(places.len())].clone(),
                false => self.literal(ty),
            };
        }
        match self.random.below(10) {
            0..=2 if has_place => places[self.random.below(places.len())].clone(),
            3 => {
                let condition = self.condition(1);
                let (then, other) = (self.value(ty, depth - 1), self.value(ty, depth - 1));
                format!("(if {condition} {{ {then} }} else {{ {other} }})")
            }
            4 | 5 => self.choice(ty, depth - 1),
            6 | 7 => self.call(ty, depth - 1),
            _ => self.made(ty, depth - 1),
        }
    }

    /// A new value of the type `ty` with parts from other values.
    fn made(&mut self, ty: Type, depth: usize) -> String {
        match ty {
            Type::Int | Type::Int8 => {
                let op = self.one(&["+", "-", "*", "+", "-"]);
                let (left, right) = (self.value(ty, depth), self.value(ty, 0));
                format!("({left} {op} {right})")
            }
            Type::Bool => self.condition(depth),
            Type::Shape => match self.random.below(4) {
                0 => "Shape::Dot".to_string(),
                1 => format!("Shape::Circle({})", self.value(Type::Int, depth)),
                2 => {
                    let first = self.value(Type::Int, depth);
                    format!("Shape::Pair({first}, {})", self.value(Type::Int8, 0))
                }
                _ => {
                    let x = self.value(Type::Int, depth);
                    format!("Shape::Move {{ x: {x}, to: {} }}", self.value(Type::Pt, 0))
                }
            },
            Type::Option if self.random.below(4) == 0 => "None".to_string(),
            Type::Option => format!("Some({})", self.value(Type::Int, depth)),
            Type::Result if self.random.below(3) == 0 => {
                format!("Err({})", self.value(Type::Int8, depth))
            }
            Type::Result => format!("Ok({})", self.value(Type::Int, depth)),
            Type::Tuple => {
                let first = self.value(Type::Int, depth);
                format!("({first}, {})", self.value(Type::Bool, 0))
            }
            _ => {
                let mut fields = Vec::new();
                for (field, ty) in ty.fields() {
                    fields.push(format!("{field}: {}", self.value(*ty, depth)));
                }
                let name = ty.name().split('[').next().unwrap();
                format!("{name} {{ {} }}", fields.join(", "))
            }
        }
    }

    /// A `match` whose arms have the type `ty`.
    fn choice(&mut self, ty: Type, depth: usize) -> String {
        let of = self.one(&[
            Type::Shape,
            Type::Option,
            Type::Result,
            Type::Tuple,
            Type::Pt,
        ]);
        let matched = self.value(of, depth);
        let (k, m) = (self.name_of_let(), self.new_name());
        let int = Type::Int;
        let guard = match self.random.below(3) {
            0 => format!(" if {k} > {}", self.random.below(4)),
            _ => String::new(),
        };
        // The pattern of each arm with its names.
        let mut arms: Vec<(String, Vec<(&str, Type)>)> = match of {
            Type::Shape => vec![
                ("Dot".to_string(), vec![]),
                (format!("Circle({k}){guard}"), vec![(&k, int)]),
                (format!("Pair(1, {m})"), vec![(&m, Type::Int8)]),
                (format!("Pair({k}, {m})"), vec![(&k, int), (&m, Type::Int8)]),
                (
                    format!("Move {{ x: {k}, to: Pt {{ x: {m}, .. }} }}"),
                    vec![(&k, int), (&m, int)],
                ),
            ],
            Type::Option => vec![
                ("Some(0)".to_string(), vec![]),
                (format!("Some({k}){guard}"), vec![(&k, int)]),
                ("None".to_string(), vec![]),
            ],
            Type::Result => vec![
                (format!("Ok({k}){guard}"), vec![(&k, int)]),
                (format!("Err({m})"), vec![(&m, Type::Int8)]),
            ],
            Type::Tuple => vec![
                (format!("({k}, true)"), vec![(&k, int)]),
                (format!("({k}, _)"), vec![(&k, int)]),
            ],
            _ => vec![
                (format!("Pt {{ x: 0..=3, y: {m} }}"), vec![(&m, Type::Int8)]),
                (format!("Pt {{ x: {k}, .. }}"), vec![(&k, int)]),
            ],
        };
        if arms.iter().any(|(pattern, _)| pattern.contains(" if ")) {
            arms.push(("_".to_string(), vec![]));
        }
        // The type of a `None` alone is not known.
        let typed = match of {
            Type::Option => "same_option",
            Type::Result => "same_result",
            _ => "",
        };
        let mut text = format!("(match {typed}({matched}) {{ ");
        for (pattern, names) in &arms {
            let scope = self.places.len();
            for (name, ty) in names {
                self.bind(name, *ty);
            }
            write!(text, "{pattern} => {}, ", self.value(ty, depth)).unwrap();
            self.places.truncate(scope);
        }
        text + "})"
    }

    /// A call of a function of the prelude, when one returns the type `ty`.
    fn call(&mut self, ty: Type, depth: usize) -> String {
        match (ty, self.random.below(9)) {
            (Type::Int, 0) => format!("pos({})", self.value(Type::Int, depth)),
            (Type::Int, 1) => format!("low({})", self.value(Type::Pt, depth)),
            (Type::Int, 2) => format!("tag({})", self.value(Type::Shape, depth)),
            (Type::Int, 3) => format!("slow({})", self.value(Type::Int, depth)),
            (Type::Int, 4) => format!("({}).room()", self.value(Type::Acct, depth)),
            (Type::Int, 5) => {
                let acct = self.value(Type::Acct, depth);
                format!("Acct::spent({acct}, {})", self.value(Type::Int, 0))
            }
            (Type::Int, 6) => format!("({}).count()", self.value(Type::Wrap, depth)),
            (Type::Int, 7) => {
                let option = self.value(Type::Option, depth);
                format!(
                    "same_option({option}).unwrap_or({})",
                    self.value(Type::Int, 0)
                )
            }
            (Type::Int, _) => format!("half({}).unwrap_or(0)", self.value(Type::Option, depth)),
            (Type::Option, _) => format!("half({})", self.value(Type::Option, depth)),
            (Type::Result, _) => format!("both({})", self.value(Type::Result, depth)),
            (Type::Wrap, _) => {
                let point = self.value(Type::Pt, depth);
                format!("keep({point}, {})", self.value(Type::Int, 0))
            }
            _ => self.made(ty, depth),
        }
    }

    fn condition(&mut self, depth: usize) -> String {
        if depth > 0 && self.random.below(3) == 0 {
            let op = self.one(&["&&", "||"]);
            let (left, right) = (self.condition(depth - 1), self.condition(depth - 1));
            return format!("({left} {op} {right})");
        }
        let places = self.visible();
        let (name, ty) = places[self.random.below(places.len())].clone();
        self.comparison(&name, ty)
    }

    fn condition_about(&mut self, name: &str, ty: Type) -> String {
        let start = format!("{name}.");
        let parts = self.visible();
        let parts = parts.iter();
        let parts = parts.filter(|(it, _)| it == name || it.starts_with(&start));
        let parts = parts.cloned().collect::<Vec<_>>();
        let (part, of) = parts[self.random.below(parts.len())].clone();
        let first = self.comparison(&part, of);
        match self.random.below(4) {
            0 => format!("({first} || {})", self.condition(0)),
            1 if ty == Type::Int => format!("tag(Shape::Circle({name})) != 1 || {first}"),
            _ => first,
        }
    }

    fn comparison(&mut self, name: &str, ty: Type) -> String {
        let ops: &[&str] = match ty {
            Type::Int | Type::Int8 => &["==", "!=", "<", "<=", ">", ">="],
            _ => &["==", "!="],
        };
        let op = self.one(ops);
        // `Pt { .. } {` is not an expression in a condition without the brackets.
        format!("{name} {op} ({})", self.value(ty, 0))
    }

    fn literal(&mut self, ty: Type) -> String {
        let values = ty.values();
        // Not the largest values: most runs would only overflow.
        let is_small = |value: &&&str| !value.contains("9223372036854775") && value.len() < 60;
        let values = values.iter().filter(is_small).copied();
        let values = values.collect::<Vec<_>>();
        self.one(&values).to_string()
    }
}

/// The name of the function whose text has `diagnostic`. Each random function is one
/// line.
fn function_with<'s>(source: &'s str, diagnostic: &Diagnostic) -> &'s str {
    let start = diagnostic.spans[0].start;
    let line = source[..start].rfind('\n').map_or(0, |end| end + 1);
    let line = source[line..].strip_prefix("fn ");
    line.map_or("", |line| line.split(['(', '[']).next().unwrap())
}

fn program(functions: &BTreeMap<String, Function>) -> String {
    let functions = functions.values().map(|it| it.text.as_str());
    let functions = functions.collect::<Vec<_>>().join("\n");
    format!("{PRELUDE}{functions}\n")
}

/// The random functions that have no error.
fn random_functions() -> BTreeMap<String, Function> {
    let mut random = Random(0x0489_0002);
    let functions = (0..FUNCTIONS).map(|index| {
        let function = Source::function(&mut random, index);
        (format!("f{index}"), function)
    });
    let mut functions = functions.collect::<BTreeMap<_, _>>();
    loop {
        let source = program(&functions) + "fn main() -> Int { 0 }\n";
        let front = check(&source, false);
        let errors = front.iter().filter(|it| it.severity == Severity::Error);
        let mut wrong = BTreeSet::new();
        for error in errors {
            // The other checks refuse some functions, such as a call that always
            // breaks a clause or a number that never fits.
            let is_expected = ["E1320", "E4001", "E4002", "E4006"].contains(&error.code.as_str());
            let name = function_with(&source, error);
            assert!(
                is_expected && functions.contains_key(name),
                "{} {}: {}",
                error.code,
                error.message,
                functions.get(name).map_or(name, |function| &function.text)
            );
            wrong.insert(name.to_string());
        }
        if wrong.is_empty() {
            return functions;
        }
        functions.retain(|name, _| !wrong.contains(name));
    }
}

fn check(source: &str, with_solver: bool) -> Vec<Diagnostic> {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("contracts.aic");
    std::fs::write(&file, source).expect("write source");
    let mut front = run_frontend(&file).expect("frontend");
    if with_solver {
        check_with_solver(&mut front);
    }
    front.diagnostics
}

/// What the solver says about one clause in one place.
struct Finding {
    function: String,
    code: String,
    /// "`requires pos`", as in the text of the panic.
    clause: String,
    /// The arguments of an example.
    args: Option<[String; 2]>,
}

impl Finding {
    fn new(functions: &BTreeMap<String, Function>, name: &str, diagnostic: &Diagnostic) -> Self {
        let Diagnostic { code, message, .. } = diagnostic;
        let owner = |start: &str| {
            let (_, rest) = message.split_once(start)?;
            rest.split('\'').next()
        };
        let clause = if message.contains("ensures contract") || message.contains("can return") {
            format!("ensures {name}")
        } else if message.contains("invariant") {
            // "the invariant `..` of 'Acct'" or "'Acct' has the invariant".
            format!("invariant {}", owner("` of '").or(owner("'")).unwrap())
        } else {
            // "'pos' requires `..`" or "fulfills `..`, which 'pos' requires".
            format!("requires {}", owner("'").unwrap())
        };
        let is_example = code == "E4007" || code == "E4008";
        let args = is_example.then(|| {
            let types = functions[name].params;
            [("a", types[0]), ("b", types[1])].map(|(name, ty)| {
                let value = message.rsplit_once(&format!("`{name} = "));
                let value = value.map(|(_, value)| value.split('`').next().unwrap());
                value.map_or(ty.values()[0].to_string(), |value| filled(ty, value))
            })
        });
        Self {
            function: name.to_string(),
            code: code.clone(),
            clause,
            args,
        }
    }
}

/// The `value` in a message with a value for each part that has no role there.
fn filled(ty: Type, value: &str) -> String {
    if value == "_" {
        return ty.values()[0].to_string();
    }
    if ty == Type::Tuple {
        let (first, second) = value[1..value.len() - 1].split_once(", ").unwrap();
        return format!(
            "({}, {})",
            filled(Type::Int, first),
            filled(Type::Bool, second)
        );
    }
    if ty == Type::Shape {
        if let Some(fields) = value.strip_prefix("Shape::Move ") {
            let fields = filled_fields(&[("x", Type::Int), ("to", Type::Pt)], fields);
            return format!("Shape::Move {fields}");
        }
    }
    if ty.fields().is_empty() {
        return value.replace('_', "0");
    }
    let (name, fields) = value.split_once(' ').unwrap();
    format!("{name} {}", filled_fields(ty.fields(), fields))
}

/// `{ x: 1, .. }` with all `fields`.
fn filled_fields(fields: &[(&str, Type)], text: &str) -> String {
    let mut parts: BTreeMap<&str, &str> = BTreeMap::new();
    let mut depth = 0;
    let text = &text[2..text.len() - 2];
    let mut start = 0;
    for (index, byte) in text.bytes().chain([b',']).enumerate() {
        match byte {
            b'{' | b'(' => depth += 1,
            b'}' | b')' => depth -= 1,
            b',' if depth == 0 => {
                let part = text[start..index].trim();
                parts.extend(part.split_once(": "));
                start = index + 1;
            }
            _ => {}
        }
    }
    let fields = fields.iter().map(|(name, ty)| {
        let value = parts.get(name).copied().unwrap_or("_");
        format!("{name}: {}", filled(*ty, value))
    });
    format!("{{ {} }}", fields.collect::<Vec<_>>().join(", "))
}

/// Runs each function with all pairs of values, and with the arguments of each
/// example. A line of the output has the function or the number of the example, and
/// the clause that the run breaks, or "none".
fn outcomes(
    functions: &BTreeMap<String, Function>,
    findings: &[Finding],
) -> BTreeMap<String, BTreeSet<String>> {
    let mut source = program(functions);
    for ty in TYPES {
        let values = ty.values().join(", ");
        writeln!(
            source,
            "fn values_{ty:?}() -> Vec[{}] {{ [{values}] }}",
            ty.name()
        )
        .unwrap();
    }
    let effects = "effects { io, panic } capabilities { io }";
    writeln!(
        source,
        "fn show[T](name: String, outcome: Result[T, PanicInfo]) -> () {effects} {{
    match outcome {{
        Ok(_) => println_str(f\"{{name}} none\"),
        Err(info) => {{ let text = info.message; println_str(f\"{{name}} {{text}}\"); }},
    }}
}}"
    )
    .unwrap();
    for (name, function) in functions {
        let [a, b] = function.params;
        writeln!(
            source,
            "fn run_{name}() -> () {effects} {{
    for a in values_{a:?}() {{ for b in values_{b:?}() {{ show(\"{name}\", panic.catch(|| {name}(a, b))); }} }}
}}"
        )
        .unwrap();
    }
    writeln!(source, "fn main() -> Int {effects} {{").unwrap();
    for name in functions.keys() {
        writeln!(source, "    run_{name}();").unwrap();
    }
    for (index, finding) in findings.iter().enumerate() {
        if let Some([a, b]) = &finding.args {
            let name = &finding.function;
            writeln!(
                source,
                "    show(\"{index}\", panic.catch(|| {name}({a}, {b})));"
            )
            .unwrap();
        }
    }
    source.push_str("    0\n}\n");

    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("runs.aic");
    std::fs::write(&file, &source).expect("write source");
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let end = &stderr[stderr.len().saturating_sub(2000)..];
    let errors = stdout.lines().filter(|line| line.starts_with("error"));
    let errors = errors.collect::<Vec<_>>();
    assert!(output.status.success(), "{errors:#?}\n{end}");
    let mut outcomes = BTreeMap::new();
    for line in stdout.lines() {
        let Some((name, text)) = line.split_once(' ') else {
            continue;
        };
        // "contract_violation{kind:requires,owner:pos}: ..", or another panic.
        let clause = text.strip_prefix("contract_violation{kind:");
        let clause = clause.and_then(|rest| rest.split('}').next());
        let clause = clause.map(|clause| clause.replace(",owner:", " "));
        let clauses: &mut BTreeSet<String> = outcomes.entry(name.to_string()).or_default();
        clauses.insert(clause.unwrap_or("none".to_string()));
    }
    outcomes
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn solver_verdicts_about_data_agree_with_real_runs() {
    let functions = random_functions();
    let source = program(&functions) + "fn main() -> Int { 0 }\n";
    let mut findings = Vec::new();
    for diagnostic in check(&source, true) {
        let name = function_with(&source, &diagnostic);
        if diagnostic.message.contains("the solver") && functions.contains_key(name)
            || diagnostic.severity == Severity::Error && functions.contains_key(name)
        {
            findings.push(Finding::new(&functions, name, &diagnostic));
        }
    }
    let outcomes = outcomes(&functions, &findings);
    let mut wrong = Vec::new();
    let mut checked = 0;
    for (name, function) in &functions {
        let of_function = || findings.iter().filter(|it| it.function == *name);
        for clause in &outcomes[name] {
            // The caller here is no function of the program.
            let is_own_requires = *clause == format!("requires {name}");
            let mut found = of_function().filter(|it| it.clause == *clause);
            let is_open = found.any(|it| it.code != "E4005");
            let is_expected = clause == "none" || is_own_requires || is_open;
            if is_expected || BROKEN_BEFORE.contains(&clause.as_str()) {
                continue;
            }
            wrong.push(format!("{name} breaks `{clause}`: {}", function.text));
        }
        checked += of_function().filter(|it| it.code == "E4005").count();
    }
    let mut examples = 0;
    for (index, finding) in findings.iter().enumerate() {
        let Some(args) = &finding.args else {
            continue;
        };
        examples += 1;
        let expected = BTreeSet::from([finding.clause.clone()]);
        let seen = &outcomes[&index.to_string()];
        if *seen != expected {
            let text = &functions[&finding.function].text;
            wrong.push(format!(
                "{args:?} breaks {seen:?}, not {expected:?}: {text}"
            ));
        }
    }
    let counts = format!(
        "{} functions, {} findings, {checked} proofs, {examples} examples",
        functions.len(),
        findings.len()
    );
    assert!(wrong.is_empty(), "{counts}\n{}", wrong.join("\n"));
    assert!(checked >= 50 && examples >= 50, "{counts}");
    println!("{counts}");
}
