//! Compares the verdicts about contracts with real runs (VERIFY-T3, #489).
//!
//! A proved clause has no check at run time, so a wrong proof gives a wrong
//! result without an error. The test makes random functions from a fixed seed
//! and asks the verifier about each clause. One program then runs the functions
//! and the clauses as ordinary code, for all pairs of some values. Each call runs
//! in a task, so a panic is an outcome too.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::Command;

use aicore::driver::run_frontend;
use tempfile::tempdir;

const FUNCTIONS: usize = 250;

const ALWAYS_FALSE: &str = "E4002 always";

/// What a clause did in some run, one bit each.
const TRUE: u32 = 1;
const FALSE: u32 = 2;
const PANIC: u32 = 4;

#[derive(Clone, Copy, PartialEq)]
enum Type {
    Int,
    Int8,
    UInt8,
    Bool,
    Float,
}

impl Type {
    fn name(self) -> &'static str {
        match self {
            Type::Int => "Int",
            Type::Int8 => "Int8",
            Type::UInt8 => "UInt8",
            Type::Bool => "Bool",
            Type::Float => "Float",
        }
    }

    fn is_integer(self) -> bool {
        matches!(self, Type::Int | Type::Int8 | Type::UInt8)
    }

    fn suffix(self) -> &'static str {
        match self {
            Type::Int8 => "i8",
            Type::UInt8 => "u8",
            _ => "",
        }
    }
}

/// Functions for conditions that the verifier does not look into.
const HELPERS: &str = r#"
fn never_Int(n: Int) -> Bool { n > 4 && n < 2 }
fn never_Int8(n: Int8) -> Bool { n > 4i8 && n < 2i8 }
fn never_UInt8(n: UInt8) -> Bool { n > 4u8 && n < 2u8 }
fn never_Bool(n: Bool) -> Bool { n && !n }
fn never_Float(n: Float) -> Bool { n > 4.0 && n < 2.0 }
"#;

/// The values hold each literal of `Source::literal`, so a comparison with one is
/// true and false in some run.
const PRELUDE: &str = r#"
import std.concurrent;
import std.io;
import std.vec;

fn values_Int() -> Vec[Int] {
    [-9223372036854775808, -8, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 8, 9223372036854775807]
}
fn values_Int8() -> Vec[Int8] { [-128i8, -8i8, -5i8, -4i8, -3i8, -2i8, -1i8, 0i8, 1i8, 2i8, 3i8, 4i8, 5i8, 6i8, 127i8] }
fn values_UInt8() -> Vec[UInt8] { [0u8, 1u8, 2u8, 3u8, 4u8, 5u8, 6u8, 8u8, 254u8, 255u8] }
fn values_Bool() -> Vec[Bool] { [true, false] }
fn values_Float() -> Vec[Float] { let zero = 0.0; [zero / zero, -1.5, 0.0, 2.0] }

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
/// to two `requires` clauses.
struct Case {
    params: [Type; 2],
    ret: Type,
    requires: String,
    reached: String,
    assumes: Vec<String>,
    ensures: String,
    body: String,
}

impl Case {
    fn random(random: &mut Random) -> Self {
        let types = [Type::Int, Type::Int8, Type::UInt8, Type::Bool, Type::Float];
        let params = [types[random.below(3)], types[random.below(5)]];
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
            let (early, late) = (self.value(ty, 0), self.literal(Type::Int));
            let inner = self.condition(0);
            format!("(if {inner} {{ return {early} }} else {{ {late} }}) > 0")
        } else {
            self.condition(2)
        };
        let (then, other) = (self.body(ty, depth - 1), self.body(ty, depth - 1));
        format!("if {condition} {{ {then} }} else {{ {other} }}")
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
            _ if ty == Type::UInt8 => name.to_string(),
            _ => format!("(-{name})"),
        }
    }

    fn literal(&mut self, ty: Type) -> String {
        match ty {
            Type::Bool => ["true", "false"][self.random.below(2)].to_string(),
            Type::Float => ["0.0", "1.5", "-1.5"][self.random.below(3)].to_string(),
            _ => {
                let sign = if ty != Type::UInt8 && self.random.below(3) == 0 {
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

/// The verdict about each clause, by the name of the function: the code, or
/// `ALWAYS_FALSE` for an `ensures` that no result can fulfill.
fn verdicts(cases: &[Case]) -> BTreeMap<String, String> {
    let mut source = HELPERS.to_string();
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
        writeln!(
            source,
            "fn requires{index}({signature}) -> Int requires {requires} {{ 0 }}"
        )
        .unwrap();
        writeln!(
            source,
            "fn reached{index}({signature}) -> Int ensures result > 0 {{ if {reached} {{ -1 }} else {{ 1 }} }}"
        )
        .unwrap();
        writeln!(
            source,
            "fn ensures{index}({signature}) -> {ret} {assumes} ensures {ensures} {{ {body} }}"
        )
        .unwrap();
    }
    source.push_str("fn main() -> Int { 0 }\n");

    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("contracts.aic");
    std::fs::write(&file, &source).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    let mut verdicts = BTreeMap::new();
    for diagnostic in &front.diagnostics {
        let line = || source[..diagnostic.spans[0].start].lines().last();
        assert!(
            diagnostic.code.starts_with("E400"),
            "{diagnostic:#?}\n{:?}",
            line()
        );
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
    let of_clauses = verdicts.keys().filter(|name| !name.starts_with("assumes"));
    assert_eq!(of_clauses.count(), 3 * cases.len());
    verdicts
}

/// What each clause did in the runs, by the name of the function.
fn outcomes(cases: &[Case]) -> BTreeMap<String, u32> {
    let mut source = [PRELUDE, HELPERS].concat();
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
        write!(
            source,
            r#"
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
    for a in values_{a}() {{
        for b in values_{b}() {{
            before = before | seen(attempt(|| -> Bool {{ requires{index}(a, b) }}));
            path = path | seen(attempt(|| -> Bool {{ reached{index}(a, b) }}));
            let runs = attempt(|| -> Bool {{ assumes{index}(a, b) }});
            assumed = assumed | seen(runs);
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
}}
"#
        )
        .unwrap();
    }
    writeln!(source, "fn main() -> Int {effects} {{").unwrap();
    for index in 0..cases.len() {
        writeln!(source, "    run{index}();").unwrap();
    }
    source.push_str("    0\n}\n");

    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("runs.aic");
    std::fs::write(&file, &source).expect("write source");
    let output = Command::new(env!("CARGO_BIN_EXE_aic"))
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

#[test]
fn verdicts_agree_with_real_runs() {
    let mut random = Random(0x489);
    let cases = (0..FUNCTIONS)
        .map(|_| Case::random(&mut random))
        .collect::<Vec<_>>();
    let verdicts = verdicts(&cases);
    let outcomes = outcomes(&cases);

    let mut counts = BTreeMap::new();
    let mut wrong = Vec::new();
    for (name, code) in &verdicts {
        *counts.entry(code.as_str()).or_insert(0) += 1;
        let seen = outcomes[name];
        // A condition that panics ends the call before it returns something.
        let is_path = name.starts_with("reached");
        let fails = if is_path { FALSE } else { FALSE | PANIC };
        let agrees = match code.as_str() {
            // Proved: true each time, and the clause cannot panic.
            "E4005" => seen & fails == 0,
            // `requires` is never true, or both clauses together are not.
            "E4001" => seen & TRUE == 0,
            // `ensures` is false for some call.
            "E4002" => seen & fails != 0,
            // `ensures` is false for each call that returns.
            ALWAYS_FALSE => seen & TRUE == 0,
            _ => true,
        };
        if !agrees {
            let case = &cases[name
                .trim_start_matches(char::is_alphabetic)
                .parse::<usize>()
                .unwrap()];
            wrong.push(format!(
                "{name} is {code}, outcomes {seen:03b}: fn({}) -> {} requires {} reached {} assumes {:?} ensures {} {{ {} }}",
                case.signature(),
                case.ret.name(),
                case.requires,
                case.reached,
                case.assumes,
                case.ensures,
                case.body
            ));
        }
    }
    assert!(wrong.is_empty(), "{counts:?}\n{}", wrong.join("\n"));
    let excluded = verdicts.keys().filter(|name| name.starts_with("assumes"));
    assert!(excluded.count() >= 10, "{counts:?}");
    for code in ["E4001", "E4002", "E4003", "E4005"] {
        assert!(counts.get(code) >= Some(&10), "too few {code}: {counts:?}");
    }
}
