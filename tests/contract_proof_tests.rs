//! Compares the verdicts about contracts with real runs (VERIFY-T3, #489).
//!
//! A proved clause has no check at run time, so a wrong proof gives a wrong
//! result without an error. The test makes random functions from a fixed seed
//! and asks the verifier about each clause. One program then runs the functions
//! and the clauses as ordinary code, for all pairs of some values. Each call runs
//! in a task, so a panic is an outcome too. The same goes for random calls: one
//! that the compiler refuses must break the clause in each run that reaches it.
//!
//! The same functions go to the solver (`liyana check --solver`) in a test that needs
//! `z3`. Its proofs must be right too, and each of its examples must break the
//! clause in a run.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::Command;

use liyana::contracts::check_with_solver;
use liyana::diagnostics::Diagnostic;
use tempfile::tempdir;

mod support;

use support::library::driver::run_frontend;

const FUNCTIONS: usize = 250;

const ALWAYS_FALSE: &str = "E4002 always";

/// What a clause did in some run, one bit each.
const TRUE: u32 = 1;
const FALSE: u32 = 2;
const PANIC: u32 = 4;

#[derive(Clone, Copy, PartialEq)]
enum Type {
    /// An integer type with its name, its suffix, and its smallest and largest
    /// value.
    Int(&'static str, &'static str, &'static str, &'static str),
    Bool,
    Float,
}

const INT: Type = Type::Int("Int", "", "-9223372036854775808", "9223372036854775807");
const INTEGERS: [Type; 10] = [
    INT,
    Type::Int("Int8", "i8", "-128", "127"),
    Type::Int("UInt8", "u8", "0", "255"),
    Type::Int("Int16", "i16", "-32768", "32767"),
    Type::Int("UInt16", "u16", "0", "65535"),
    Type::Int("Int32", "i32", "-2147483648", "2147483647"),
    Type::Int("UInt32", "u32", "0", "4294967295"),
    Type::Int("UInt64", "u64", "0", "18446744073709551615"),
    Type::Int(
        "Int128",
        "i128",
        "-170141183460469231731687303715884105728",
        "170141183460469231731687303715884105727",
    ),
    Type::Int(
        "UInt128",
        "u128",
        "0",
        "340282366920938463463374607431768211455",
    ),
];

impl Type {
    fn name(self) -> &'static str {
        match self {
            Type::Int(name, ..) => name,
            Type::Bool => "Bool",
            Type::Float => "Float",
        }
    }

    fn is_integer(self) -> bool {
        matches!(self, Type::Int(..))
    }

    fn is_signed(self) -> bool {
        matches!(self, Type::Int(_, _, min, _) if min != "0")
    }

    fn suffix(self) -> &'static str {
        match self {
            Type::Int(_, suffix, ..) => suffix,
            _ => "",
        }
    }

    /// The values for the runs. They hold each literal of `Source::literal`, so a
    /// comparison with one is true and false in some run.
    fn values(self) -> String {
        let Type::Int(_, suffix, min, max) = self else {
            return match self {
                Type::Bool => "[true, false]",
                _ => "let zero = 0.0; [zero / zero, -1.5, 0.0, 2.0]",
            }
            .to_string();
        };
        let small = if self.is_signed() { -5..=6 } else { 0..=6 };
        let small = small.map(|value| value.to_string());
        let values = [min.to_string()].into_iter().chain(small);
        let mut values = values.chain([max.to_string()]).collect::<Vec<_>>();
        values.dedup();
        let values = values.iter().map(|value| format!("{value}{suffix}"));
        format!("[{}]", values.collect::<Vec<_>>().join(", "))
    }
}

/// Functions for conditions that the verifier does not look into.
fn helpers() -> String {
    let mut helpers = String::new();
    for ty in INTEGERS {
        let (name, suffix) = (ty.name(), ty.suffix());
        writeln!(
            helpers,
            "fn never_{name}(n: {name}) -> Bool {{ n > 4{suffix} && n < 2{suffix} }}"
        )
        .unwrap();
    }
    helpers.push_str("fn never_Bool(n: Bool) -> Bool { n && !n }\n");
    helpers.push_str("fn never_Float(n: Float) -> Bool { n > 4.0 && n < 2.0 }\n");
    helpers
}

const PRELUDE: &str = r#"
import std.concurrent;
import std.io;
import std.vec;

fn attempt[T](work: Fn() -> T) -> Option[T] effects { concurrency } capabilities { concurrency } {
    match join_value(spawn(work)) {
        Ok(value) => Some(value),
        Err(_) => None(),
    }
}
fn seen(clause: Option[Bool]) -> Int {
    match clause {
        Some(value) => if value { 1 } else { 2 },
        None => 4,
    }
}
"#;

/// Three functions with the parameters `a` and `b`: one with a `requires` clause,
/// one that returns a wrong result when the condition `reached` is true, and one
/// with a random body and an `ensures` clause, which can use what it `assumes`: up
/// to two `requires` clauses. The function `caller` calls the first one.
struct Case {
    params: [Type; 2],
    ret: Type,
    requires: String,
    reached: String,
    assumes: Vec<String>,
    ensures: String,
    body: String,
    /// The body of a function that can call `CALLEE`.
    caller: String,
}

impl Case {
    fn random(random: &mut Random) -> Self {
        let first = INTEGERS[random.below(10)];
        let second = match random.below(4) {
            0 => INTEGERS[random.below(10)],
            1 => [Type::Bool, Type::Float][random.below(2)],
            _ => first,
        };
        let params = [first, second];
        let ret = params[random.below(2)];
        let mut names = vec![("a", params[0]), ("b", params[1])];
        let mut source = Source {
            random,
            names: &names,
        };
        let depth = 1 + source.random.below(3);
        let body = source.body(ret, depth);
        let requires = source.condition(2);
        let reached = source.condition(1);
        let assumes = [0, 0, 1, 2, 2][source.random.below(5)];
        let assumes = (0..assumes).map(|_| source.condition(1)).collect();
        let caller = source.caller(params);
        names.push(("result", ret));
        let ensures = Source {
            random,
            names: &names,
        }
        .clause_about_result(ret);
        Self {
            params,
            ret,
            requires,
            reached,
            assumes,
            ensures,
            body,
            caller,
        }
    }

    fn signature(&self) -> String {
        let [a, b] = self.params;
        format!("a: {}, b: {}", a.name(), b.name())
    }
}

/// Random source text over the names in scope.
struct Source<'s> {
    random: &'s mut Random,
    names: &'s [(&'static str, Type)],
}

impl Source<'_> {
    /// Values of type `ty`: an expression, or an `if` with one in each branch.
    fn body(&mut self, ty: Type, depth: usize) -> String {
        if depth == 0 || self.random.below(5) == 0 {
            let value = self.value(ty, 1);
            return match self.random.below(8) {
                0 => format!("return {value}"),
                1 => format!("let t = {value}; t"),
                _ => value,
            };
        }
        let condition = if self.random.below(8) == 0 {
            let (early, late) = (self.value(ty, 0), self.literal(INT));
            let inner = self.condition(0);
            format!("(if {inner} {{ return {early} }} else {{ {late} }}) > 0")
        } else {
            self.condition(2)
        };
        let (then, other) = (self.body(ty, depth - 1), self.body(ty, depth - 1));
        format!("if {condition} {{ {then} }} else {{ {other} }}")
    }

    /// A body with a call of `CALLEE`, which has parameters of the types `params`.
    fn caller(&mut self, params: [Type; 2]) -> String {
        let [first, second] = params;
        let (value, other) = (self.value(first, 1), self.value(second, 1));
        let call = format!("CALLEE({value}, {other})");
        let condition = self.condition(1);
        match self.random.below(8) {
            0 => call,
            1 => format!("if {condition} {{ return 0; }} {call}"),
            2 => format!("if {condition} {{ {call} }} else {{ 0 }}"),
            3 => format!("let t = {value}; if {condition} {{ 0 }} else {{ CALLEE(t, {other}) }}"),
            4 => {
                let (old, new) = (self.literal(first), self.literal(first));
                format!("let mut t = {old}; if {condition} {{ t = {new}; }} CALLEE(t, {other})")
            }
            5 => format!("for i in 0..2 {{ if {condition} {{ return {call}; }} }} 0"),
            6 => {
                let last = self.literal(first);
                format!("match a {{ ..={last} => CALLEE(a, {other}), _ => 0 }}")
            }
            _ => {
                let inner = self.condition(1);
                format!("if {condition} {{ if {inner} {{ {call} }} else {{ 0 }} }} else {{ 0 }}")
            }
        }
    }

    fn condition(&mut self, depth: usize) -> String {
        let choice = self.random.below(if depth == 0 { 6 } else { 12 });
        match choice {
            0..=5 => self.comparison(),
            6 | 7 => format!(
                "({} && {})",
                self.condition(depth - 1),
                self.condition(depth - 1)
            ),
            8 | 9 => format!(
                "({} || {})",
                self.condition(depth - 1),
                self.condition(depth - 1)
            ),
            10 => format!("!({})", self.condition(depth - 1)),
            _ => ["true", "false"][self.random.below(2)].to_string(),
        }
    }

    fn comparison(&mut self) -> String {
        let (name, ty) = self.names[self.random.below(self.names.len())];
        match self.random.below(12) {
            0 => return format!("never_{}({name})", ty.name()),
            1 if ty.is_integer() => return format!("({name} * {name}) < 0{}", ty.suffix()),
            _ => {}
        }
        if ty == Type::Bool && self.random.below(2) == 0 {
            return name.to_string();
        }
        self.comparison_with(name, ty)
    }

    fn comparison_with(&mut self, name: &str, ty: Type) -> String {
        let op = ["==", "!=", "<", "<=", ">", ">="];
        let op = op[self.random.below(if ty == Type::Bool { 2 } else { 6 })];
        let left = match self.random.below(4) {
            0 if ty.is_integer() => self.value(ty, 1),
            _ => name.to_string(),
        };
        let right = match self.random.below(4) {
            0 => name.to_string(),
            1 => self.value(ty, 1),
            _ => self.literal(ty),
        };
        format!("{left} {op} {right}")
    }

    fn clause_about_result(&mut self, ty: Type) -> String {
        let first = self.comparison_with("result", ty);
        match self.random.below(4) {
            0 => format!("{first} || {}", self.condition(0)),
            1 => format!("!({first} && {})", self.condition(0)),
            _ => first,
        }
    }

    fn value(&mut self, ty: Type, depth: usize) -> String {
        let names = self.names.iter().filter(|(_, of)| *of == ty);
        let names = names.map(|(name, _)| *name).collect::<Vec<_>>();
        if names.is_empty() || self.random.below(3) == 0 {
            return self.literal(ty);
        }
        let name = names[self.random.below(names.len())];
        if depth == 0 || !ty.is_integer() || self.random.below(2) == 0 {
            return name.to_string();
        }
        // The compiler refuses constant arithmetic that always fails, so the
        // left side is a name and a divisor is not zero.
        match self.random.below(7) {
            0 | 1 => format!("({name} + {})", self.value(ty, depth - 1)),
            2 | 3 => format!("({name} - {})", self.value(ty, depth - 1)),
            4 => format!("({name} * {})", self.value(ty, depth - 1)),
            5 => {
                let op = ["/", "%"][self.random.below(2)];
                let divisor = names[self.random.below(names.len())];
                format!("({name} {op} {divisor})")
            }
            _ if !ty.is_signed() => name.to_string(),
            _ => format!("(-{name})"),
        }
    }

    fn literal(&mut self, ty: Type) -> String {
        match ty {
            Type::Bool => ["true", "false"][self.random.below(2)].to_string(),
            Type::Float => ["0.0", "1.5", "-1.5"][self.random.below(3)].to_string(),
            _ => {
                let sign = if ty.is_signed() && self.random.below(3) == 0 {
                    "-"
                } else {
                    ""
                };
                format!("{sign}{}{}", self.random.below(6), ty.suffix())
            }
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

/// The functions of `cases` with their contracts, and `caller`. A function whose
/// name `is_left_out` has no contract, and an empty body when it is a caller.
fn functions(cases: &[Case], is_left_out: &dyn Fn(&str) -> bool) -> String {
    let mut source = helpers();
    for (index, case) in cases.iter().enumerate() {
        let (signature, ret) = (case.signature(), case.ret.name());
        let Case {
            requires,
            reached,
            ensures,
            body,
            ..
        } = case;
        let assumes = case.assumes.iter();
        let assumes = assumes.map(|clause| format!("requires {clause} "));
        let assumes = assumes.collect::<String>();
        let caller = case.caller.replace("CALLEE", &format!("requires{index}"));
        let mut add = |name: &str, ret: &str, contract: String, body: String| {
            let name = format!("{name}{index}");
            let (contract, body) = match is_left_out(&name) {
                true if name.starts_with("caller") => (String::new(), "0".to_string()),
                true => (String::new(), body),
                false => (contract, body),
            };
            writeln!(
                source,
                "fn {name}({signature}) -> {ret} {contract} {{ {body} }}"
            )
            .unwrap();
        };
        add(
            "requires",
            "Int",
            format!("requires {requires}"),
            "0".to_string(),
        );
        let body_of_reached = format!("if {reached} {{ -1 }} else {{ 1 }}");
        add(
            "reached",
            "Int",
            "ensures result > 0".to_string(),
            body_of_reached,
        );
        add(
            "ensures",
            ret,
            format!("{assumes} ensures {ensures}"),
            body.clone(),
        );
        add("caller", "Int", String::new(), caller);
    }
    source.push_str("fn main() -> Int { 0 }\n");
    source
}

/// The name of the function whose text has `diagnostic`. Each function of
/// [`functions`] is one line.
fn function_with(source: &str, diagnostic: &Diagnostic) -> String {
    let line = source[..diagnostic.spans[0].start].lines().last();
    let name = line.and_then(|line| line.strip_prefix("fn ")?.split('(').next());
    name.expect("function name").to_string()
}

/// The verdict about each clause, by the name of the function: the code, or
/// `ALWAYS_FALSE` for an `ensures` that no result can fulfill. `caller` has one
/// only when its call is an error.
fn verdicts(cases: &[Case]) -> BTreeMap<String, String> {
    let source = functions(cases, &|_| false);
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("contracts.liy");
    std::fs::write(&file, &source).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    let mut verdicts = BTreeMap::new();
    for diagnostic in &front.diagnostics {
        let is_clause = diagnostic.code.starts_with("E400") || diagnostic.code == "E4018";
        assert!(is_clause, "{diagnostic:#?}");
        if diagnostic.code == "E4006" {
            let name = function_with(&source, diagnostic);
            assert!(name.starts_with("caller"), "{diagnostic:#?}");
            verdicts.insert(name, diagnostic.code.clone());
            continue;
        }
        let name = diagnostic
            .message
            .split('\'')
            .nth(1)
            .expect("function name");
        if name.starts_with("ensures") && diagnostic.message.starts_with("requires") {
            if diagnostic.code == "E4001" {
                let name = name.replace("ensures", "assumes");
                verdicts.insert(name, diagnostic.code.clone());
            }
            continue;
        }
        let never = diagnostic.code == "E4002" && diagnostic.message.ends_with("always false");
        let verdict = if never {
            ALWAYS_FALSE
        } else {
            &diagnostic.code
        };
        verdicts.insert(name.to_string(), verdict.to_string());
    }
    let is_of_clause = |name: &&String| !name.starts_with("assumes") && !name.starts_with("caller");
    let of_clauses = verdicts.keys().filter(is_of_clause);
    assert_eq!(of_clauses.count(), 3 * cases.len());
    verdicts
}

/// Arguments with which the solver breaks a clause.
struct Example {
    /// `reached`, `ensures` or `caller`, with the number of the case.
    function: String,
    a: String,
    b: String,
}

impl Example {
    /// Reads "... for `a = 1` and `b = true`". A parameter that is not there can
    /// have any value.
    fn new(cases: &[Case], function: String, message: &str) -> Self {
        let index = index_of(&function);
        let [a, b] = [("a", 0), ("b", 1)].map(|(name, position)| {
            let ty = cases[index].params[position];
            let start = format!("`{name} = ");
            match message.rsplit_once(&start) {
                Some((_, value)) => {
                    format!("{}{}", value.split('`').next().unwrap(), ty.suffix())
                }
                None => {
                    assert!(ty == Type::Float, "{function}: {message}");
                    "1.5".to_string()
                }
            }
        });
        Self { function, a, b }
    }
}

fn index_of(function: &str) -> usize {
    let index = function.trim_start_matches(char::is_alphabetic);
    index.parse().expect("the number of a case")
}

/// What the solver says about the clauses and calls without an error in `known`.
fn solver_verdicts(
    cases: &[Case],
    known: &BTreeMap<String, String>,
) -> (BTreeMap<String, String>, Vec<Example>) {
    let is_error = |name: &str| {
        let code = known.get(name).map(String::as_str);
        matches!(code, Some("E4001" | "E4002" | "E4006" | ALWAYS_FALSE))
    };
    let is_left_out = |name: &str| is_error(name) || is_error(&name.replace("ensures", "assumes"));
    let source = functions(cases, &is_left_out);
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("contracts.liy");
    std::fs::write(&file, &source).expect("write source");
    let mut front = run_frontend(&file).expect("frontend");
    check_with_solver(&mut front);
    let mut verdicts = BTreeMap::new();
    let mut examples = Vec::new();
    for diagnostic in &front.diagnostics {
        let Diagnostic { code, message, .. } = diagnostic;
        let function = function_with(&source, diagnostic);
        match code.as_str() {
            "E4003" if message.contains("the solver") => {}
            "E4005" if message.contains("the solver") => {}
            "E4007" | "E4008" => {
                examples.push(Example::new(cases, function.clone(), message));
            }
            "E4003" | "E4005" | "E4018" => continue,
            _ => panic!("{diagnostic:#?}"),
        }
        let before = verdicts.insert(function, code.clone());
        assert_eq!(before, None, "{diagnostic:#?}");
    }
    (verdicts, examples)
}

/// What each clause did in the runs, by the name of the function. The key of an
/// example is its function with ` example`.
fn outcomes(cases: &[Case], examples: &[Example]) -> BTreeMap<String, u32> {
    let mut source = [PRELUDE, &helpers()].concat();
    for ty in INTEGERS.into_iter().chain([Type::Bool, Type::Float]) {
        let (name, values) = (ty.name(), ty.values());
        writeln!(source, "fn values_{name}() -> Vec[{name}] {{ {values} }}").unwrap();
    }
    let effects = "effects { io, concurrency } capabilities { io, concurrency }";
    for (index, case) in cases.iter().enumerate() {
        let (signature, ret) = (case.signature(), case.ret.name());
        let [a, b] = case.params.map(Type::name);
        let Case {
            requires,
            reached,
            ensures,
            body,
            ..
        } = case;
        let assumes = match case.assumes.as_slice() {
            [] => "true".to_string(),
            clauses => clauses.join(" && "),
        };
        let caller = case.caller.replace("CALLEE", &format!("target{index}"));
        write!(
            source,
            r#"
fn target{index}({signature}) -> Int {{ if requires{index}(a, b) {{ 1 }} else {{ 2 }} }}
fn caller{index}({signature}) -> Int {{ {caller} }}
fn body{index}({signature}) -> {ret} {{ {body} }}
fn requires{index}({signature}) -> Bool {{ {requires} }}
fn reached{index}({signature}) -> Bool {{ !({reached}) }}
fn assumes{index}({signature}) -> Bool {{ {assumes} }}
fn ensures{index}({signature}, result: {ret}) -> Bool {{ {ensures} }}
fn run{index}() -> () {effects} {{
    let mut before = 0;
    let mut path = 0;
    let mut assumed = 0;
    let mut after = 0;
    let mut called = 0;
    for a in values_{a}() {{
        for b in values_{b}() {{
            before = before | seen(attempt(|| -> Bool {{ requires{index}(a, b) }}));
            path = path | seen(attempt(|| -> Bool {{ reached{index}(a, b) }}));
            let runs = attempt(|| -> Bool {{ assumes{index}(a, b) }});
            assumed = assumed | seen(runs);
            called = called | (match attempt(|| -> Int {{ caller{index}(a, b) }}) {{ Some(value) => value, None => 4 }});
            match attempt(|| -> {ret} {{ body{index}(a, b) }}) {{
                Some(value) if runs == Some(true) => {{ after = after | seen(attempt(|| -> Bool {{ ensures{index}(a, b, value) }})); }},
                _ => (),
            }}
        }}
    }}
    println_str(f"requires{index} {{before}}");
    println_str(f"reached{index} {{path}}");
    println_str(f"assumes{index} {{assumed}}");
    println_str(f"ensures{index} {{after}}");
    println_str(f"caller{index} {{called}}");
}}
"#
        )
        .unwrap();
    }
    writeln!(source, "fn main() -> Int {effects} {{").unwrap();
    for index in 0..cases.len() {
        writeln!(source, "    run{index}();").unwrap();
    }
    for Example { function, a, b } in examples {
        let index = index_of(function);
        let clause = |clause| format!("seen(attempt(|| -> Bool {{ {clause} }}))");
        let run = if function.starts_with("caller") {
            format!("match attempt(|| -> Int {{ {function}({a}, {b}) }}) {{ Some(value) => value, None => 4 }}")
        } else if function.starts_with("reached") {
            clause(format!("{function}({a}, {b})"))
        } else {
            let result = format!("body{index}({a}, {b})");
            clause(format!(
                "!assumes{index}({a}, {b}) || {function}({a}, {b}, {result})"
            ))
        };
        writeln!(source, "    println_str(f\"{function}example {{{run}}}\");").unwrap();
    }
    source.push_str("    0\n}\n");

    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("runs.liy");
    std::fs::write(&file, &source).expect("write source");
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let end = &stderr[stderr.len().saturating_sub(2000)..];
    assert!(output.status.success(), "{stdout}\n{end}");
    let outcomes = stdout.lines().filter_map(|line| line.split_once(' '));
    outcomes
        .map(|(name, seen)| (name.to_string(), seen.parse().expect("outcomes")))
        .collect()
}

fn random_cases() -> Vec<Case> {
    let mut random = Random(0x489);
    let cases = (0..FUNCTIONS).map(|_| Case::random(&mut random));
    cases.collect()
}

/// Asserts that no code in `verdicts` contradicts a run, and that each of the
/// `codes` is there often enough to say something.
fn assert_agrees(
    cases: &[Case],
    verdicts: &BTreeMap<String, String>,
    outcomes: &BTreeMap<String, u32>,
    codes: &[&str],
) {
    let mut counts = BTreeMap::new();
    let mut wrong = Vec::new();
    for (name, code) in verdicts {
        *counts.entry(code.as_str()).or_insert(0) += 1;
        let seen = outcomes[name];
        // A condition that panics ends the call before it returns something.
        let is_path = name.starts_with("reached") || name.starts_with("caller");
        let fails = if is_path { FALSE } else { FALSE | PANIC };
        let agrees = match code.as_str() {
            // Proved: true each time, and the clause cannot panic.
            "E4005" | "E4018" => seen & fails == 0,
            // `requires` is never true, or both clauses together are not. No call
            // that is reached fulfills it.
            "E4001" | "E4006" => seen & TRUE == 0,
            // `ensures` is false for some call.
            "E4002" => seen & fails != 0,
            // `ensures` is false for each call that returns.
            ALWAYS_FALSE => seen & TRUE == 0,
            // The example breaks the clause.
            "E4007" | "E4008" => outcomes[&format!("{name}example")] == FALSE,
            _ => true,
        };
        if !agrees {
            let case = &cases[index_of(name)];
            wrong.push(format!(
                "{name} is {code}, outcomes {seen:03b}: fn({}) -> {} requires {} reached {} assumes {:?} ensures {} {{ {} }} caller {{ {} }}",
                case.signature(),
                case.ret.name(),
                case.requires,
                case.reached,
                case.assumes,
                case.ensures,
                case.body,
                case.caller
            ));
        }
    }
    assert!(wrong.is_empty(), "{counts:?}\n{}", wrong.join("\n"));
    for code in codes {
        assert!(counts.get(code) >= Some(&10), "too few {code}: {counts:?}");
    }
    println!("{counts:?}");
}

#[test]
fn verdicts_agree_with_real_runs() {
    let cases = random_cases();
    let verdicts = verdicts(&cases);
    let excluded = verdicts.keys().filter(|name| name.starts_with("assumes"));
    assert!(excluded.count() >= 10);
    let codes = ["E4001", "E4002", "E4003", "E4005", "E4006"];
    assert_agrees(&cases, &verdicts, &outcomes(&cases, &[]), &codes);
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn solver_verdicts_agree_with_real_runs() {
    let cases = random_cases();
    let (verdicts, examples) = solver_verdicts(&cases, &verdicts(&cases));
    let outcomes = outcomes(&cases, &examples);
    let codes = ["E4005", "E4007", "E4008"];
    assert_agrees(&cases, &verdicts, &outcomes, &codes);
}
