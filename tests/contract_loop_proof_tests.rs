//! Compares the verdicts about loop clauses and `decreases` with real runs
//! (VERIFY-T4, #490).
//!
//! A proved clause has no check at run time, so a wrong proof gives a loop without
//! an end or a wrong value without an error. The test makes random loops and random
//! recursive functions from a fixed seed. Each of them is in one program two times:
//!
//! - `real` has the clauses, and the compiler says what it proved.
//! - `plain` has no clause. Code of the test checks what a clause means, and says
//!   which check failed first.
//!
//! Both run with all pairs of some values, and must end in the same way. In a test
//! that needs `z3`, each example of the solver must break its clause in a run too.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::process::Command;

use liyana::contracts::check_with_solver;
use liyana::diagnostics::Diagnostic;
use tempfile::tempdir;

mod support;

use support::library::driver::run_frontend;

const LOOPS: usize = 260;
const RECURSIONS: usize = 160;

/// More rounds or calls than this one end a plain run. No proof takes that many with
/// the numbers that a loop without overflow gets to here.
const ROUNDS: usize = 60;

const PRELUDE: &str = r#"
import std.io;
import std.panic;
import std.string;
import std.vec;

fn check(result: Result[Bool, PanicInfo]) -> Int {
    match result { Ok(is_true) => if is_true { 1 } else { 0 }, Err(_) => 2 }
}
fn end(result: Result[String, PanicInfo]) -> String {
    match result { Ok(text) => text, Err(info) => kind(info.message) }
}
fn kind(message: String) -> String {
    for name in ["loop_invariant", "decreases", "requires", "deep", "clause"] {
        if string.contains(message, name) { return name; };
    };
    "panic"
}
fn stop(message: String) -> Int effects { io, panic } capabilities { io } { panic(message); 0 }
"#;

/// A `UInt8` that the compiler does not know. An `Int` can get this value, and is still an
/// `Int`: 1 less than 0 is -1.
const BYTE: &str = "
fn byte(n: Int) -> UInt8 { let small: UInt8 = if n > 1 { 3 } else { 0 }; small }
";

#[derive(Clone, Copy, PartialEq)]
struct Type {
    name: &'static str,
    suffix: &'static str,
    is_signed: bool,
    values: &'static str,
}

const TYPES: [Type; 3] = [
    Type {
        name: "Int",
        suffix: "",
        is_signed: true,
        values: "-9223372036854775807, -4, -1, 0, 1, 2, 5, 14, 9223372036854775807",
    },
    Type {
        name: "Int8",
        suffix: "i8",
        is_signed: true,
        values: "-128i8, -4i8, -1i8, 0i8, 1i8, 2i8, 5i8, 14i8, 127i8",
    },
    Type {
        name: "UInt8",
        suffix: "u8",
        is_signed: false,
        values: "0u8, 1u8, 2u8, 3u8, 5u8, 14u8, 250u8, 255u8",
    },
];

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

/// A place where a clause can fail, with the values of a run that says so.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Place {
    /// Where the loop starts, for the invariant with this number.
    Start(usize),
    /// After a pass.
    Again(usize),
    /// The measure of a loop is negative, or not smaller.
    Bounded,
    Smaller,
    /// The measure of the call with this number.
    Call(usize),
}

struct Case {
    name: String,
    ty: Type,
    requires: Option<String>,
    invariants: Vec<String>,
    measure: Option<String>,
    /// The body of the loop, or of the function with `SELF0(` and so on for its calls.
    body: String,
    /// Only for a loop: its condition and the first values of `i` and `j`.
    condition: Option<(String, [String; 2])>,
}

struct Source<'r> {
    random: &'r mut Random,
    ty: Type,
    names: &'static [&'static str],
}

impl Source<'_> {
    fn literal(&mut self) -> String {
        match self.ty.is_signed && self.random.below(4) == 0 {
            true => format!("-{}", 1 + self.random.below(4)),
            false => self.random.below(7).to_string(),
        }
    }

    fn name(&mut self) -> &'static str {
        self.random.pick(self.names)
    }

    fn value(&mut self) -> String {
        match self.random.below(7) {
            0 | 1 => self.literal(),
            2 => format!("{} + {}", self.name(), self.random.below(3)),
            3 => format!("{} - {}", self.name(), self.name()),
            4 => format!("{} / {}", self.name(), 2 + self.random.below(2)),
            5 => format!("{} % {}", self.name(), 2 + self.random.below(3)),
            _ => self.name().to_string(),
        }
    }

    fn comparison(&mut self) -> String {
        let op = self
            .random
            .pick(&["<", "<=", ">", ">=", "==", "!=", "<", ">="]);
        let left = match self.random.below(4) {
            0 => self.value(),
            _ => self.name().to_string(),
        };
        format!("{left} {op} {}", self.value())
    }

    fn condition(&mut self) -> String {
        let first = self.comparison();
        match self.random.below(6) {
            0 => format!("{first} && {}", self.comparison()),
            1 => format!("{first} || {}", self.comparison()),
            2 => format!("!({first})"),
            _ => first,
        }
    }

    fn requires(&mut self) -> Option<String> {
        let small = "a >= 0 && a <= 20 && b >= 0 && b <= 20";
        match self.random.below(8) {
            0..=2 => Some(small.to_string()),
            3 => Some("a > 0".to_string()),
            4 => Some("a < b".to_string()),
            5 => Some("b != 0 && a <= 100".to_string()),
            _ => None,
        }
    }

    /// An `Int` over the names.
    fn measure(&mut self, likely: &[&str]) -> String {
        let is_signed = self.ty.is_signed;
        let name = |source: &mut Self| match is_signed {
            true => source.name().to_string(),
            false => format!("({} as Int)", source.name()),
        };
        match self.random.below(9) {
            0 => format!("{} + {}", name(self), name(self)),
            1 => format!("{} - {}", name(self), name(self)),
            2 => format!("{} * 2 + {}", name(self), name(self)),
            3 => name(self),
            _ => {
                let text = self.random.pick(likely);
                let words = text.split(' ').map(|word| {
                    let is_name = !is_signed && self.names.contains(&word);
                    match is_name {
                        true => format!("({word} as Int)"),
                        false => word.to_string(),
                    }
                });
                words.collect::<Vec<_>>().join(" ")
            }
        }
    }

    fn statement(&mut self) -> String {
        let place = self.random.pick(&["i", "j"]);
        match self.random.below(14) {
            0 | 1 => format!("{place} += {};", 1 + self.random.below(3)),
            2 => format!("{place} -= {};", 1 + self.random.below(2)),
            3 => format!("{place} = {};", self.value()),
            4 => "j += i;".to_string(),
            5 => format!("if {} {{ continue; }};", self.condition()),
            6 => format!("if {} {{ break; }};", self.condition()),
            7 => format!("if {} {{ {place} += 1; continue; }};", self.condition()),
            8 => {
                let (condition, first) = (self.condition(), self.value());
                format!(
                    "{place} = if {condition} {{ {first} }} else {{ {} }};",
                    self.value()
                )
            }
            9 => {
                let other = self.random.pick(&["i", "j"]);
                let condition = self.condition();
                format!("if {condition} {{ {place} += 1; }} else {{ {other} -= 1; }};")
            }
            10 => format!("for _ in 0..2 {{ {place} += 1; }};"),
            // Without a change of `place` on the other way.
            11 | 12 if self.ty.name == "Int" => {
                let (condition, small) = (self.condition(), self.name());
                format!(
                    "let k = if {condition} {{ byte({small}) }} else {{ {place} + 1 }}; {place} = k - 1;"
                )
            }
            _ => {
                let ty = self.ty.name;
                format!("let k: {ty} = {}; {place} = k;", self.value())
            }
        }
    }
}

fn random_loop(random: &mut Random, index: usize) -> Case {
    let ty = TYPES[[0, 0, 1, 2][random.below(4)]];
    let names = &["i", "j", "a", "b"];
    let mut source = Source { random, ty, names };
    let requires = source.requires();
    // A loop that counts up, one that counts down, or any other one.
    let (condition, first, mut body, likely): (_, _, _, &[&str]) = match source.random.below(5) {
        0 | 1 => {
            let end = source.random.pick(&["a", "b", "10"]);
            let op = source.random.pick(&["<", "<", "<=", "!="]);
            let step = source.random.pick(&["1", "1", "1", "2"]);
            let likely: &[&str] = match end {
                "a" => &["a - i", "a - i", "a - i + 1", "a * a - i * a"],
                "b" => &["b - i", "b - i", "b - i + 2"],
                _ => &["10 - i", "10 - i", "11 - i"],
            };
            let start = source.random.pick(&["0", "0", "1", "a", "b"]);
            (
                format!("i {op} {end}"),
                start.to_string(),
                format!("i += {step};"),
                likely,
            )
        }
        2 => {
            let step = source
                .random
                .pick(&["i -= 1;", "i -= 1;", "i = i / 2;", "i -= 2;"]);
            let start = source.random.pick(&["a", "b", "9"]);
            (
                source
                    .random
                    .pick(&["i > 0", "i > 0", "i != 0", "i >= 0"])
                    .to_string(),
                start.to_string(),
                step.to_string(),
                &["i", "i", "i + 1", "i * i"],
            )
        }
        3 => {
            let body = source.random.pick(&[
                "if a > j { i += 1; } else { j -= 1; };",
                "let mid = i + (j - i) / 2; if mid > b { j = mid; } else { i = mid + 1; };",
                "if i < 3 { i += 2; } else { i += 1; };",
            ]);
            let likely: &[&str] = &["j - i", "j - i", "j - i + 1"];
            (
                "i < j".to_string(),
                source.random.pick(&["0", "a"]).to_string(),
                body.to_string(),
                likely,
            )
        }
        _ => {
            let (condition, first) = (source.condition(), source.value());
            // The locals have no value there.
            let first = first.replace('i', "a").replace('j', "b");
            (
                condition,
                first,
                source.statement(),
                &["a - i", "i", "j", "b - j"],
            )
        }
    };
    let condition = match source.random.below(6) {
        0 => format!("{condition} && {}", source.comparison()),
        _ => condition,
    };
    let second = source.random.pick(&["0", "1", "a", "b", "i"]).to_string();
    for _ in 0..[0, 0, 1, 1, 2][source.random.below(5)] {
        let statement = source.statement();
        match source.random.below(2) {
            0 => body = format!("{body} {statement}"),
            _ => body = format!("{statement} {body}"),
        }
    }
    let mut invariants = Vec::new();
    for _ in 0..[0, 1, 1, 2, 2][source.random.below(5)] {
        let invariant = match source.random.below(3) {
            0 => source.condition(),
            _ => source
                .random
                .pick(&[
                    "i * i >= 0",
                    "i * i <= a * a",
                    "i >= 0",
                    "i <= a",
                    "i <= b",
                    "0 <= i",
                    "j >= 0",
                    "i <= 10",
                    "j <= b",
                    "a > 0",
                    "i + j >= 0",
                    "j <= i",
                ])
                .to_string(),
        };
        if !invariants.contains(&invariant) {
            invariants.push(invariant);
        }
    }
    let measure = match source.random.below(7) == 0 && !invariants.is_empty() {
        true => None,
        false => Some(source.measure(likely)),
    };
    Case {
        name: format!("loop{index}"),
        ty,
        requires,
        invariants,
        measure,
        body,
        condition: Some((condition, [first, second])),
    }
}

fn random_recursion(random: &mut Random, index: usize) -> Case {
    let ty = TYPES[[0, 0, 1, 2][random.below(4)]];
    let names = &["a", "b"];
    let mut source = Source { random, ty, names };
    let requires = source.requires();
    let guard = match source.random.below(4) {
        0 => source.condition(),
        _ => source
            .random
            .pick(&["a <= 0", "b <= 0", "a >= b", "a == 0", "b == 0", "a <= 1"])
            .to_string(),
    };
    let call = |source: &mut Source, number: usize| {
        let arguments = match source.random.below(3) {
            0 => format!("{}, {}", source.value(), source.value()),
            _ => source
                .random
                .pick(&[
                    "a - 1, b",
                    "a, b - 1",
                    "b, a % b",
                    "a + 1, b",
                    "a / 2, b",
                    "a - 1, b + 1",
                    "a - 1, 9",
                    "b, a - 1",
                ])
                .to_string(),
        };
        format!("SELF{number}({arguments})")
    };
    let first = call(&mut source, 0);
    let body = match source.random.below(5) {
        0 => {
            let condition = source.condition();
            let second = call(&mut source, 1);
            format!("if {condition} {{ {first} }} else {{ {second} }}")
        }
        1 => format!("let mut k = 0; for _ in 0..1 {{ k += {first}; }}; k"),
        2 => format!("let f = || -> Int {{ {first} }}; f()"),
        3 => format!("1 + {first}"),
        _ => first,
    };
    Case {
        name: format!("call{index}"),
        ty,
        requires,
        invariants: Vec::new(),
        measure: Some(source.measure(&["a", "a", "b", "b - a", "a + b", "a * 10 + b"])),
        body: format!("if {guard} {{ 0 }} else {{ {body} }}"),
        condition: None,
    }
}

impl Case {
    /// The function with its clauses.
    fn real(&self) -> String {
        let Self { name, ty, body, .. } = self;
        let ty = ty.name;
        let requires = self
            .requires
            .iter()
            .map(|clause| format!(" requires {clause}"));
        let requires = requires.collect::<String>();
        let invariants = self
            .invariants
            .iter()
            .map(|clause| format!(" invariant {clause}"));
        let measure = self
            .measure
            .iter()
            .map(|clause| format!(" decreases {clause}"));
        let clauses = invariants.chain(measure).collect::<String>();
        match &self.condition {
            Some((condition, [i, j])) => format!(
                "fn {name}(a: {ty}, b: {ty}) -> String{requires} {{ let mut i: {ty} = {i}; let mut j: {ty} = {j}; \
                 while {condition}{clauses} {{ {body} }}; f\"{{(i as Int)}} {{(j as Int)}}\" }}\n"
            ),
            None => {
                let body = body.replace("SELF0(", &format!("{name}("));
                let body = body.replace("SELF1(", &format!("{name}("));
                format!("fn {name}(a: {ty}, b: {ty}) -> Int{requires}{clauses} {{ {body} }}\n")
            }
        }
    }

    /// The same without clauses. It gives `bits text` or panics.
    fn plain(&self) -> String {
        let Self { name, ty, body, .. } = self;
        let ty = ty.name;
        let mut source = String::new();
        let requires = self.requires.as_deref().unwrap_or("true");
        writeln!(
            source,
            "fn requires_{name}(a: {ty}, b: {ty}) -> Bool {{ {requires} }}"
        )
        .unwrap();
        let Some((condition, [i, j])) = &self.condition else {
            let measure = self.measure.as_ref().unwrap();
            let call = |number| format!("plain_{name}(own, {number}, depth + 1, ");
            let body = body.replace("SELF0(", &call(0)).replace("SELF1(", &call(1));
            writeln!(
                source,
                r#"fn measure_{name}(a: {ty}, b: {ty}) -> Int {{ ({measure}) as Int }}
fn plain_{name}(outer: Int, call: Int, depth: Int, a: {ty}, b: {ty}) -> Int effects {{ io, panic }} capabilities {{ io }} {{
    if !requires_{name}(a, b) {{ return stop("requires"); }};
    let own = match panic.catch(|| -> Int {{ measure_{name}(a, b) }}) {{ Ok(value) => value, Err(_) => return stop("clause") }};
    if call >= 0 {{
        if outer < 0 || own >= outer {{ println_str(f"at {name} {{call}} false"); return stop("decreases"); }};
        println_str(f"at {name} {{call}} true");
    }};
    if depth > {ROUNDS} {{ return stop("deep"); }};
    {body}
}}
fn text_{name}(a: {ty}, b: {ty}) -> String effects {{ io, panic }} capabilities {{ io }} {{ let n = plain_{name}(-1, -1, 0, a, b); f"0 {{n}}" }}"#
            )
            .unwrap();
            return source;
        };
        let names = format!("a: {ty}, b: {ty}, i: {ty}, j: {ty}");
        let mut checks = String::new();
        for (number, invariant) in self.invariants.iter().enumerate() {
            writeln!(
                source,
                "fn invariant{number}_{name}({names}) -> Bool {{ {invariant} }}"
            )
            .unwrap();
            writeln!(
                checks,
                r#"        let seen{number} = check(panic.catch(|| -> Bool {{ invariant{number}_{name}(a, b, x, y) }}));
        bits = bits | ((if pass == 0 {{ 1 }} else {{ 4 }}) * (if seen{number} == 1 {{ 1 }} else {{ 2 }}) * {});
        if seen{number} == 0 {{ return f"{{bits}} loop_invariant"; }};
        if seen{number} == 2 {{ return f"{{bits}} clause"; }};"#,
                1 << (4 * number)
            )
            .unwrap();
        }
        let mut measured = String::new();
        if let Some(measure) = &self.measure {
            writeln!(
                source,
                "fn measure_{name}({names}) -> Int {{ ({measure}) as Int }}"
            )
            .unwrap();
            writeln!(
                measured,
                r#"        let own = match panic.catch(|| -> Int {{ measure_{name}(a, b, x, y) }}) {{ Ok(value) => value, Err(_) => return f"{{bits | 2560}} clause" }};
        if own < 0 {{ return f"{{bits | 512}} decreases"; }};
        bits = bits | 256;
        if pass > 0 && own >= last {{ return f"{{bits | 2048}} decreases"; }};
        bits = bits | (if pass > 0 {{ 1024 }} else {{ 0 }});
        last = own;"#
            )
            .unwrap();
        }
        writeln!(
            source,
            r#"fn text_{name}(a: {ty}, b: {ty}) -> String {{
    let mut i: {ty} = {i};
    let mut j: {ty} = {j};
    let mut bits = 0;
    let mut pass = 0;
    let mut last = 0;
    while true {{
        let x = i;
        let y = j;
{checks}        if !({condition}) {{ break; }};
{measured}        pass += 1;
        if pass > {ROUNDS} {{ return f"{{bits}} deep"; }};
        {body}
    }};
    f"{{bits}} {{(i as Int)}} {{(j as Int)}}"
}}"#
        )
        .unwrap();
        source
    }

    /// What a run with the number `bits` saw at `place`: true, and false or a panic.
    fn seen(bits: u32, place: Place) -> (bool, bool) {
        let first = match place {
            Place::Start(number) => 4 * number,
            Place::Again(number) => 4 * number + 2,
            Place::Bounded => 8,
            Place::Smaller => 10,
            Place::Call(_) => return (false, false),
        };
        (bits >> first & 1 != 0, bits >> (first + 1) & 1 != 0)
    }
}

/// What the compiler or the solver says about a place of a function.
#[derive(Debug)]
struct Verdict {
    function: String,
    places: Vec<Place>,
    code: String,
    message: String,
}

fn random_cases() -> Vec<Case> {
    let mut random = Random(0x490);
    let mut cases = (0..LOOPS)
        .map(|index| random_loop(&mut random, index))
        .collect::<Vec<_>>();
    cases.extend((0..RECURSIONS).map(|index| random_recursion(&mut random, index)));
    cases
}

/// The places that `diagnostic` is about, with the function around them.
fn verdict(cases: &[Case], source: &str, diagnostic: &Diagnostic) -> Option<Verdict> {
    let Diagnostic { code, message, .. } = diagnostic;
    let span = &diagnostic.spans[0];
    let line = source[..span.start].lines().last()?;
    let name = line.strip_prefix("fn ")?.split('(').next()?;
    let case = cases.iter().find(|case| case.name == name)?;
    let text = &source[span.start..span.end];
    let calls = || {
        let call = format!("{name}(");
        let calls = line[line.find(" {")?..].matches(&call).count();
        Some(vec![Place::Call(calls)])
    };
    let is_about = |words: &str| message.contains(words);
    let places = if is_about("invariant") && !is_about("struct") {
        let number = case.invariants.iter().position(|it| it == text)?;
        match () {
            () if is_about("when the loop starts") => vec![Place::Start(number)],
            () if is_about("after each pass") => vec![Place::Again(number)],
            () => vec![Place::Start(number), Place::Again(number)],
        }
    } else if is_about("is negative in each pass") {
        vec![Place::Bounded]
    } else if is_about("does not get smaller in this loop") {
        vec![Place::Smaller]
    } else if is_about("measure of a loop") || is_about("in each pass") {
        vec![Place::Bounded, Place::Smaller]
    } else if is_about("measure of '") && code == "E4005" {
        vec![Place::Call(0), Place::Call(1)]
    } else if is_about("easure") {
        calls()?
    } else {
        return None;
    };
    Some(Verdict {
        function: name.to_string(),
        places,
        code: code.clone(),
        message: message.clone(),
    })
}

/// The verdicts about the functions `is_there` keeps, and the functions with errors.
fn verdicts(
    cases: &[Case],
    is_there: &dyn Fn(&Case) -> bool,
    with_solver: bool,
) -> (Vec<Verdict>, BTreeSet<String>) {
    let functions = cases.iter().filter(|case| is_there(case)).map(Case::real);
    let source = functions.collect::<String>() + BYTE + "fn main() -> Int { 0 }\n";
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("loops.liy");
    std::fs::write(&file, &source).expect("write source");
    let mut front = run_frontend(&file).expect("frontend");
    if with_solver {
        check_with_solver(&mut front);
    }
    let mut errors = BTreeSet::new();
    let mut verdicts = Vec::new();
    for diagnostic in &front.diagnostics {
        let is_expected = [
            "E4001", "E4003", "E4005", "E4006", "E4007", "E4012", "E4013", "E4018",
        ];
        let code = diagnostic.code.as_str();
        let line = source[..diagnostic.spans[0].start].lines().last().unwrap();
        assert!(is_expected.contains(&code), "{line}\n{diagnostic:?}");
        let name = line.trim_start_matches("fn ").split('(').next().unwrap();
        if !matches!(code, "E4003" | "E4005" | "E4018") {
            errors.insert(name.to_string());
        }
        verdicts.extend(verdict(cases, &source, diagnostic));
    }
    (verdicts, errors)
}

/// How the runs of a function ended.
#[derive(Default)]
struct Runs {
    /// The bits and the end of each plain run, and the end of the real one.
    ends: Vec<(String, u32, String, Option<String>)>,
    /// Whether the measure of each call was right, and whether it was wrong.
    calls: BTreeMap<usize, (bool, bool)>,
}

/// Runs the functions. Those `without_real` have errors, so only the plain ones run.
/// `examples` are further arguments.
fn runs(
    cases: &[Case],
    without_real: &BTreeSet<String>,
    examples: &[(String, [String; 2])],
) -> BTreeMap<String, Runs> {
    let effects = "effects { io, panic } capabilities { io }";
    let mut source = format!("{PRELUDE}{BYTE}");
    for Type { name, values, .. } in TYPES {
        writeln!(source, "fn values_{name}() -> Vec[{name}] {{ [{values}] }}").unwrap();
    }
    for case in cases {
        let (name, ty) = (&case.name, case.ty.name);
        source.push_str(&case.plain());
        let real = if without_real.contains(name) {
            "\"-\"".to_string()
        } else {
            source.push_str(&case.real());
            let text = match case.condition {
                Some(_) => format!("{name}(a, b)"),
                None => format!("let n = {name}(a, b); f\"{{n}}\""),
            };
            format!("if expected.ends_with(\"deep\") {{ \"-\" }} else {{ end(panic.catch(|| -> String {{ {text} }})) }}")
        };
        write!(
            source,
            r#"
fn try_{name}(place: String, a: {ty}, b: {ty}) -> () {effects} {{
    if requires_{name}(a, b) {{
        let plain = panic.catch(|| -> String {{ text_{name}(a, b) }});
        let expected = match plain {{ Ok(text) => text, Err(info) => "0 " + kind(info.message) }};
        let real = {real};
        println_str(f"{{place}} {name} {{(a as Int)}},{{(b as Int)}} {{expected}} | {{real}}");
    }};
}}
fn all_{name}() -> () {effects} {{
    for a in values_{ty}() {{ for b in values_{ty}() {{ try_{name}("run", a, b); }}; }};
}}
"#
        )
        .unwrap();
    }
    writeln!(source, "fn main() -> Int {effects} {{").unwrap();
    for case in cases {
        writeln!(source, "    all_{}();", case.name).unwrap();
    }
    for (name, [a, b]) in examples {
        writeln!(source, "    try_{name}(\"example\", {a}, {b});").unwrap();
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
    let errors = stdout.lines().skip_while(|line| !line.starts_with("error"));
    let errors = errors.take(20).collect::<Vec<_>>().join("\n");
    assert!(output.status.success(), "{errors}\n{stderr}");
    let mut runs = BTreeMap::<String, Runs>::new();
    for line in stdout.lines() {
        let words = line.split(' ').collect::<Vec<_>>();
        if words[0] == "at" {
            let call = words[2].parse().expect("a number");
            let seen = runs.entry(words[1].to_string()).or_default();
            let seen = seen.calls.entry(call).or_default();
            match words[3] {
                "true" => seen.0 = true,
                _ => seen.1 = true,
            }
            continue;
        }
        let (plain, real) = line.split_once(" | ").expect("two ends");
        let plain = plain.splitn(5, ' ').collect::<Vec<_>>();
        let [place, name, arguments, bits, plain] = plain[..] else {
            panic!("{line}");
        };
        let place = format!("{place} {arguments}");
        let bits = bits.parse().expect("bits");
        let real = Some(real.to_string()).filter(|real| real != "-");
        let runs = runs.entry(name.to_string()).or_default();
        runs.ends.push((place, bits, plain.to_string(), real));
    }
    runs
}

/// The verdicts that a run contradicts, and the runs whose two ends differ.
fn contradictions(
    cases: &[Case],
    verdicts: &[Verdict],
    runs: &BTreeMap<String, Runs>,
) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut add = |name: &str, what: String| {
        let case = cases.iter().find(|case| case.name == name).unwrap();
        wrong.push(format!("{what}\n    {}", case.real()));
    };
    for (name, runs) in runs {
        for (place, _, plain, real) in &runs.ends {
            let plain = if plain == "clause" { "panic" } else { plain };
            if real.as_ref().is_some_and(|real| real != plain) {
                add(name, format!("{place}: {plain}, but {real:?}"));
            }
        }
    }
    let none = Runs::default();
    for verdict in verdicts {
        let runs = runs.get(&verdict.function).unwrap_or(&none);
        for place in &verdict.places {
            let (mut is_true, mut is_false) = match place {
                Place::Call(number) => runs.calls.get(number).copied().unwrap_or_default(),
                _ => (false, false),
            };
            for (_, bits, ..) in &runs.ends {
                let seen = Case::seen(*bits, *place);
                is_true |= seen.0;
                is_false |= seen.1;
            }
            let is_wrong = match verdict.code.as_str() {
                "E4005" => is_false,
                // Without the solver, the clause is false in each run.
                "E4012" | "E4013" if !verdict.message.contains(" for `") => is_true,
                _ => false,
            };
            if is_wrong {
                add(&verdict.function, format!("{place:?}: {verdict:?}"));
            }
        }
    }
    wrong
}

/// Checks that there are at least as many verdicts of each kind, so they say something.
fn assert_counts(verdicts: &[Verdict], least: &[(&str, &str, usize)]) {
    let mut counts = BTreeMap::new();
    for verdict in verdicts {
        let kind = verdict.function.trim_end_matches(char::is_numeric);
        *counts.entry((verdict.code.as_str(), kind)).or_insert(0) += 1;
    }
    println!("{counts:?}");
    for (code, kind, least) in least {
        let count = counts.get(&(*code, *kind)).copied().unwrap_or(0);
        assert!(count >= *least, "too few {code} {kind}: {counts:?}");
    }
}

/// A loop that a `break` can leave, and two clauses about the values after it. On the way
/// of the `break`, neither the condition is false nor has the invariant to be true.
struct AfterLoop {
    case: Case,
    /// The invariant of a second loop, which does not change `i` and `j`.
    invariant: String,
    /// About `result`, which is `i`.
    ensures: String,
}

fn random_after_loop(random: &mut Random, index: usize) -> AfterLoop {
    let mut case = random_loop(random, index);
    case.name = format!("after{index}");
    let (names, ty) = (&["i", "j", "a", "b"], case.ty);
    let mut source = Source { random, ty, names };
    if source.random.below(5) > 0 {
        let change = match source.random.below(3) {
            0 => source.statement(),
            _ => String::new(),
        };
        let condition = source.condition();
        let leave = format!("if {condition} {{ {change} break; }};");
        case.body = match source.random.below(2) {
            0 => format!("{leave} {}", case.body),
            _ => format!("{} {leave}", case.body),
        };
    }
    let (condition, _) = case.condition.as_ref().unwrap();
    let likely = (case.invariants.iter())
        .cloned()
        .chain([format!("!({condition})"), format!("({condition})")])
        .collect::<Vec<_>>();
    let mut clause = |names: &'static [&'static str]| {
        source.names = names;
        match source.random.below(4) {
            0 => source.condition(),
            _ => likely[source.random.below(likely.len())].clone(),
        }
    };
    let invariant = clause(names);
    // The locals have no name there.
    let ensures = loop {
        let ensures = clause(&["i", "a", "b"]);
        let words = ensures.split(|it: char| !it.is_alphanumeric());
        if words.clone().all(|word| word != "j") {
            break ensures;
        }
    };
    AfterLoop {
        case,
        invariant,
        ensures,
    }
}

impl AfterLoop {
    /// The first loop with its clauses, before `end`.
    fn function(&self, name: &str, ensures: &str, end: &str) -> String {
        let real = self.case.real();
        let (head, loops) = real.split_once(" -> String").unwrap();
        let (requires, body) = loops.split_once(" { ").unwrap();
        let (body, _) = body.rsplit_once(" f\"").unwrap();
        let (_, arguments) = head.split_once('(').unwrap();
        let ty = self.case.ty.name;
        format!("fn {name}({arguments} -> {ty}{requires}{ensures} {{ {body} {end} }}\n")
    }

    /// The function with both clauses.
    fn real(&self) -> String {
        let ensures = self.ensures.replace('i', "result");
        let second = format!(
            "let mut once = 0; while once < 1 invariant {} {{ once += 1; }}; i",
            self.invariant
        );
        let ensures = format!(" ensures {ensures}");
        self.function(&self.case.name, &ensures, &second)
    }

    /// A function that prints whether each clause is true after the first loop.
    fn probe(&self) -> String {
        let Self {
            case,
            invariant,
            ensures,
        } = self;
        let (name, ty) = (&case.name, case.ty.name);
        let end = format!(
            r#"let x = i; let y = j;
            let first = check(panic.catch(|| -> Bool {{ invariant_{name}(a, b, x, y) }}));
            let second = check(panic.catch(|| -> Bool {{ ensures_{name}(a, b, x) }}));
            println_str(f"seen {name} {{first}} {{second}} {{(a as Int)}} {{(b as Int)}}"); i"#
        );
        let function = self.function(&format!("probe_{name}"), "", &end);
        // A loop without a measure can have no end.
        let body = format!("{{ {} }}", case.body);
        let limited = format!(
            "{{ rounds += 1; if rounds > {ROUNDS} {{ panic(\"deep\"); }}; {} }}",
            case.body
        );
        let function = function.replacen(&body, &limited, 1);
        let function = function.replacen("{ let mut i:", "{ let mut rounds = 0; let mut i:", 1);
        assert!(function.contains("rounds = 0") && function.contains("rounds += 1"));
        let function = function.replacen(
            &format!("-> {ty}"),
            &format!("-> {ty} effects {{ io, panic }} capabilities {{ io }}"),
            1,
        );
        let requires = case.requires.as_deref().unwrap_or("true");
        format!(
            r#"fn requires_{name}(a: {ty}, b: {ty}) -> Bool {{ {requires} }}
fn invariant_{name}(a: {ty}, b: {ty}, i: {ty}, j: {ty}) -> Bool {{ {invariant} }}
fn ensures_{name}(a: {ty}, b: {ty}, i: {ty}) -> Bool {{ {ensures} }}
{function}fn all_{name}() -> () effects {{ io, panic }} capabilities {{ io }} {{
    for a in values_{ty}() {{ for b in values_{ty}() {{
        if requires_{name}(a, b) {{ let _ = panic.catch(|| -> {ty} {{ probe_{name}(a, b) }}); }};
    }}; }};
}}
"#
        )
    }
}

/// Compares the verdicts about the clauses after a loop with real runs. Gives the number
/// of proofs after a loop with a `break`: of an invariant, and of an `ensures` clause.
fn check_clauses_after_loops(with_solver: bool) -> [usize; 2] {
    let mut random = Random(0x4900);
    let cases = (0..LOOPS).map(|index| random_after_loop(&mut random, index));
    let cases = cases.collect::<Vec<_>>();
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("after.liy");
    let check = |cases: &[&AfterLoop], with_solver| {
        let source = cases.iter().map(|case| case.real()).collect::<String>();
        let source = source + BYTE + "fn main() -> Int { 0 }\n";
        std::fs::write(&file, &source).expect("write source");
        let mut front = run_frontend(&file).expect("frontend");
        if with_solver {
            check_with_solver(&mut front);
        }
        (source, front.diagnostics)
    };
    let name_at = |source: &str, at: usize| {
        let line = source[..at].lines().last().unwrap_or_default();
        let name = line.trim_start_matches("fn ").split('(').next();
        name.unwrap_or_default().to_string()
    };

    // The solver runs only for a program without an error.
    let (source, diagnostics) = check(&cases.iter().collect::<Vec<_>>(), false);
    let errors = diagnostics.iter().filter(|it| it.is_error());
    let errors = errors.map(|it| {
        assert!(
            matches!(
                it.code.as_str(),
                "E4001" | "E4002" | "E4006" | "E4007" | "E4012" | "E4013"
            ),
            "{it:?}"
        );
        name_at(&source, it.spans[0].start)
    });
    let errors = errors.collect::<BTreeSet<_>>();
    let good = |case: &&AfterLoop| !errors.contains(&case.case.name);
    let good = cases.iter().filter(good).collect::<Vec<_>>();
    let (source, diagnostics) = check(&good, with_solver);

    let mut runs = format!("{PRELUDE}{BYTE}");
    for Type { name, values, .. } in TYPES {
        writeln!(runs, "fn values_{name}() -> Vec[{name}] {{ [{values}] }}").unwrap();
    }
    runs.extend(good.iter().map(|case| case.probe()));
    runs.push_str("fn main() -> Int effects { io, panic } capabilities { io } {\n");
    runs.extend(
        good.iter()
            .map(|it| format!("    all_{}();\n", it.case.name)),
    );
    runs.push_str("    0\n}\n");
    std::fs::write(&file, &runs).expect("write source");
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .output();
    let output = output.expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let errors = stdout.lines().filter(|line| line.starts_with("error"));
    let errors = errors.take(20).collect::<Vec<_>>().join("\n");
    assert!(output.status.success(), "{errors}");
    let mut wrong_at = BTreeMap::<(String, bool), String>::new();
    for line in stdout.lines().filter(|line| line.starts_with("seen ")) {
        let words = line.split(' ').collect::<Vec<_>>();
        let (invariant, ensures) = (words[2], words[3]);
        // The function ends at an invariant that is not true, and never gets to `ensures`.
        let failed = match invariant {
            "1" if ensures == "1" => continue,
            "1" => true,
            _ => false,
        };
        wrong_at.insert((words[1].to_string(), failed), line.to_string());
    }

    let mut proofs = [0; 2];
    let mut wrong = Vec::new();
    let is_proof = |it: &&Diagnostic| matches!(it.code.as_str(), "E4005" | "E4018");
    for diagnostic in diagnostics.iter().filter(is_proof) {
        let at = diagnostic.spans[0].start;
        let name = name_at(&source, at);
        let line = source[..at].lines().last().unwrap();
        let is_ensures = line.ends_with(" ensures ");
        // A proof of the invariant after a pass counts on the check before the first one.
        let is_second =
            line.contains("while once < 1") && !diagnostic.message.contains("after each pass");
        if !is_ensures && !is_second {
            continue;
        }
        let case = good.iter().find(|case| case.case.name == name).unwrap();
        if case.case.body.contains("break") {
            proofs[usize::from(is_ensures)] += 1;
        }
        if let Some(run) = wrong_at.get(&(name, is_ensures)) {
            wrong.push(format!("{run}: {diagnostic:?}\n    {}", case.real()));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    // The clauses that nothing proves are wrong in some runs.
    assert!(wrong_at.len() > 50, "{}", wrong_at.len());
    proofs
}

#[test]
fn a_proof_after_a_loop_knows_the_ways_out_of_it() {
    let [invariants, ensures] = check_clauses_after_loops(false);
    assert!(invariants >= 40 && ensures >= 4, "{invariants} {ensures}");
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn a_proof_of_the_solver_after_a_loop_knows_the_ways_out_of_it() {
    let [invariants, ensures] = check_clauses_after_loops(true);
    assert!(invariants >= 50 && ensures >= 30, "{invariants} {ensures}");
}

/// A total function that calls one with a `requires` clause, or makes a struct with an
/// `invariant`, has no error only when neither can panic. The test makes random functions
/// and runs each one with all pairs of some values.
#[test]
fn a_total_function_without_an_error_does_not_panic() {
    const FUNCTIONS: usize = 400;
    let mut random = Random(0x4901);
    let mut functions = Vec::new();
    for index in 0..FUNCTIONS {
        let ty = TYPES[[0, 0, 1, 2][random.below(4)]];
        let clause = Source {
            random: &mut random,
            ty,
            names: &["n", "m"],
        }
        .condition();
        let names = &["a", "b"];
        let mut source = Source {
            random: &mut random,
            ty,
            names,
        };
        let conditions = [source.condition(), source.condition()];
        let values = [(); 4].map(|()| match source.random.below(3) {
            0 => source.literal(),
            _ => source.name().to_string(),
        });
        // Often the condition is the clause, with the arguments in the place of its names.
        let same = clause.replace('n', &format!("({})", values[0]));
        let same = same.replace('m', &format!("({})", values[1]));
        let first = match source.random.below(3) {
            0 => conditions[0].clone(),
            1 => same,
            _ => format!("{same} && {}", conditions[0]),
        };
        let requires = source.requires().map(|it| format!(" requires {it}"));
        let is_call = source.random.below(2) == 0;
        let make = |n: &str, m: &str| match is_call {
            true => format!("met{index}({n}, {m})"),
            false => format!("Met{index} {{ n: {n}, m: {m} }}.n"),
        };
        let (one, two) = (make(&values[0], &values[1]), make(&values[2], &values[3]));
        let other = match source.random.below(3) {
            0 => format!("if {} {{ {two} }} else {{ a }}", conditions[1]),
            _ => "b".to_string(),
        };
        let ty = ty.name;
        let met = match is_call {
            true => {
                format!("total fn met{index}(n: {ty}, m: {ty}) -> {ty} requires {clause} {{ n }}")
            }
            false => format!("struct Met{index} {{ n: {ty}, m: {ty} }} invariant {clause}"),
        };
        let requires = requires.unwrap_or_default();
        let body = format!("if {first} {{ {one} }} else {{ {other} }}");
        // Sometimes `b` comes from a pattern, and only its conditions are known.
        let body = match random.below(4) {
            0 => format!("match Some(b) {{ Some(b) => {{ {body} }}, None => a }}"),
            1 => format!("match Some(b) {{ Some(b @ 0..=3) => {{ {body} }}, _ => a }}"),
            _ => body,
        };
        let function = format!(
            "{met}\ntotal fn f{index}(a: {ty}, b: {ty}) -> {ty}{requires} \
             {{ {body} }}\n"
        );
        functions.push((index, ty, requires, function));
    }

    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("total.liy");
    let mut open = BTreeSet::new();
    let mut wrong = BTreeSet::new();
    // The compiler looks for calls that always break a clause only without other errors.
    for _ in 0..2 {
        let mut source = String::new();
        for (index, .., text) in &functions {
            if !wrong.contains(index) {
                source += &match open.contains(index) {
                    true => text.replace("total fn", "fn"),
                    false => text.clone(),
                };
            }
        }
        source += "fn main() -> Int { 0 }\n";
        std::fs::write(&file, &source).expect("write source");
        let front = run_frontend(&file).expect("frontend");
        for diagnostic in front.diagnostics.iter().filter(|it| it.is_error()) {
            let line = source[..diagnostic.spans[0].start].lines().last().unwrap();
            let name = line.split(['(', ' ']).find(|word| {
                let number = word.trim_start_matches(['m', 'e', 't', 'M', 'f']);
                number.len() < word.len() && number.parse::<usize>().is_ok()
            });
            let name = name.unwrap_or_else(|| panic!("{line} {diagnostic:?}"));
            let index = name.trim_start_matches(|it: char| !it.is_ascii_digit());
            let index = index.parse::<usize>().unwrap();
            match diagnostic.code.as_str() {
                // The run without `total` shows whether it panics.
                "E2015" if name.starts_with('f') => open.insert(index),
                "E2015" | "E4001" | "E4004" | "E4006" => wrong.insert(index),
                _ => panic!("{line} {diagnostic:?}"),
            };
        }
    }

    let mut runs = PRELUDE.to_string();
    for Type { name, values, .. } in TYPES {
        writeln!(runs, "fn values_{name}() -> Vec[{name}] {{ [{values}] }}").unwrap();
    }
    let mut calls = String::new();
    for (index, ty, requires, function) in &functions {
        if wrong.contains(index) {
            continue;
        }
        let function = match open.contains(index) {
            true => function.replace("total fn", "fn"),
            false => function.clone(),
        };
        let requires = requires.strip_prefix(" requires ").unwrap_or("true");
        write!(
            runs,
            r#"{function}fn all{index}() -> () effects {{ io, panic }} capabilities {{ io }} {{
    for a in values_{ty}() {{ for b in values_{ty}() {{
        if panic.catch(|| -> Bool {{ {requires} }}).unwrap_or(false) {{
            if panic.catch(|| -> {ty} {{ f{index}(a, b) }}).is_err() {{ println_str("panic {index}"); return; }};
        }};
    }}; }};
}}
"#
        )
        .unwrap();
        writeln!(calls, "    all{index}();").unwrap();
    }
    write!(
        runs,
        "fn main() -> Int effects {{ io, panic }} capabilities {{ io }} {{\n{calls}    0\n}}\n"
    )
    .unwrap();
    std::fs::write(&file, &runs).expect("write source");
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .output();
    let output = output.expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let errors = stdout.lines().filter(|line| line.starts_with("error"));
    let errors = errors.take(20).collect::<Vec<_>>().join("\n");
    assert!(output.status.success(), "{errors}");
    let panics = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("panic "));
    let panics = panics.map(|index| index.parse::<usize>().unwrap());
    let panics = panics.collect::<BTreeSet<_>>();
    let false_proofs = panics.difference(&open).map(|index| &functions[*index].3);
    let false_proofs = false_proofs.collect::<Vec<_>>();
    assert!(false_proofs.is_empty(), "{false_proofs:#?}");
    let proved = FUNCTIONS - open.union(&wrong).count();
    let open_with_panic = panics.len();
    println!(
        "proved {proved}, open {}, with a panic {open_with_panic}, wrong {}",
        open.len(),
        wrong.len()
    );
    assert!(
        proved >= 100 && open_with_panic >= 50,
        "{proved} {open_with_panic}"
    );
}

/// A value of a small type can be at a place for a larger one. What is true for each value
/// of the small type says nothing about the place.
#[test]
fn a_place_for_a_large_type_can_have_a_value_of_a_small_one() {
    // The function has `n: UInt8`, which is 0, and `m: Int`, which is 3.
    let cases = [
        (
            "let x = if m == 3 { n } else { m }; let y = x - 1;",
            "m != 3 || y >= 0",
        ),
        (
            "let x = match m { 3 => n, _ => m }; let y = x - 1;",
            "m != 3 || y >= 0",
        ),
        (
            "let x = loop { if m == 3 { break n; }; break m; }; let y = x - 1;",
            "m != 3 || y >= 0",
        ),
        ("let y: Int = (if m == 3 { n } else { n }) - 1;", "y >= 0"),
        ("let y: Int = (match m { 3 => n, _ => n }) - 1;", "y >= 0"),
        (
            "let y = -(if m == 3 { n + 1 } else { m });",
            "m != 3 || y >= 0",
        ),
        (
            "let y = ((if m == 3 { n } else { m }) - 4) / 2;",
            "m != 3 || y >= 0",
        ),
        (
            "let y = (if m == 3 { n + 1 } else { m }) << 9;",
            "m != 3 || y <= 255",
        ),
        (
            "let x = if m == 3 { n + 99 } else { m }; let y = x * x;",
            "m != 3 || y <= 255",
        ),
        (
            "let mut y = if m == 3 { n } else { m }; y -= 1;",
            "m != 3 || y >= 0",
        ),
        ("let mut y = m; y = n; y -= 1;", "y >= 0"),
        ("let mut y = xs[0]; y = n; y -= 1;", "y >= 0"),
        (
            "let mut y = if m == 3 { n } else { m }; for _ in 0..2 { y = y - 5; };",
            "m != 3 || y >= 0",
        ),
        (
            "let mut b = Pair { v: m, w: m }; b.v = n; let y = b.v - 1;",
            "y >= 0",
        ),
        ("let b = Pair { v: n, w: m }; let y = b.v - 1;", "y >= 0"),
        (
            "let b: Same[Int] = Same { v: n }; let y = b.v - 1;",
            "y >= 0",
        ),
        ("let y = second(m, n) - 1;", "y >= 0"),
        (
            "let g = |k: Int| -> Int { if k == 0 { n } else { k } }; let y = g(0) - 1;",
            "y >= 0",
        ),
        (
            "let o: Option[Int] = Some(n); let y = match o { Some(x) => x - 1, None => 0 };",
            "y >= 0",
        ),
    ];
    let mut source = "import std.io;
import std.panic;
import std.vec;
struct Pair { v: Int, w: Int }
struct Same[T] { v: T }
fn second[T](a: T, b: T) -> T { b }
"
    .to_string();
    let mut calls = String::new();
    for (index, (code, invariant)) in cases.iter().enumerate() {
        writeln!(
            source,
            "fn f{index}(n: UInt8, m: Int, xs: Vec[Int]) -> Int {{ {code} let mut i = 0; \
             while i < 1 invariant {invariant} {{ i += 1; }}; y }}"
        )
        .unwrap();
        writeln!(
            calls,
            "    println_str(match panic.catch(|| -> Int {{ f{index}(0, 3, [4]) }}) {{ \
             Ok(y) => f\"{index}: {{y}}\", Err(info) => f\"{index}: {{info.message}}\" }});"
        )
        .unwrap();
    }
    source += &format!(
        "fn main() -> Int effects {{ io, panic }} capabilities {{ io }} {{\n{calls}    0\n}}\n"
    );
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("small.liy");
    std::fs::write(&file, &source).expect("write source");
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .output();
    let output = output.expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines = stdout.lines().collect::<Vec<_>>();
    let expected = (0..cases.len()).map(|index| {
        format!("{index}: contract_violation{{kind:loop_invariant,owner:f{index}}}: loop_invariant failed in f{index}")
    });
    assert_eq!(lines, expected.collect::<Vec<_>>(), "{output:?}");
}

#[test]
fn verdicts_about_loops_agree_with_real_runs() {
    let cases = random_cases();
    let (verdicts, errors) = verdicts(&cases, &|_| true, false);
    let runs = runs(&cases, &errors, &[]);
    let wrong = contradictions(&cases, &verdicts, &runs);
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    let least = [
        ("E4003", "loop", 100),
        ("E4003", "call", 50),
        ("E4005", "loop", 100),
        ("E4005", "call", 10),
        ("E4012", "loop", 10),
        ("E4013", "loop", 10),
        ("E4013", "call", 10),
    ];
    assert_counts(&verdicts, &least);
    // The clauses that stay checks at run time fail in some runs.
    let ends = runs.values().flat_map(|runs| &runs.ends);
    let mut counts = BTreeMap::new();
    for (.., real) in ends {
        let real = real.as_deref().unwrap_or("-");
        *counts.entry(real).or_insert(0) += 1;
    }
    for end in ["loop_invariant", "decreases", "requires", "panic"] {
        assert!(counts.get(end) >= Some(&20), "too few {end}: {counts:?}");
    }
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn verdicts_of_the_solver_about_loops_agree_with_real_runs() {
    let cases = random_cases();
    let (_, errors) = verdicts(&cases, &|_| true, false);
    // The solver runs only for a program without an error.
    let is_there = |case: &Case| !errors.contains(&case.name);
    let (verdicts, _) = verdicts(&cases, &is_there, true);
    let mut examples = Vec::new();
    let mut expected = Vec::new();
    for verdict in &verdicts {
        let Verdict {
            function, message, ..
        } = verdict;
        if !matches!(verdict.code.as_str(), "E4012" | "E4013") {
            continue;
        }
        let case = cases.iter().find(|case| case.name == *function).unwrap();
        let arguments = ["a", "b"].map(|name| {
            let value = message.rsplit_once(&format!("`{name} = "));
            let value = value.map_or("1", |(_, value)| value.split('`').next().unwrap());
            format!("{value}{}", case.ty.suffix)
        });
        examples.push((function.clone(), arguments));
        expected.push(verdict);
    }
    let runs = runs(&cases, &errors, &examples);
    let mut wrong = contradictions(&cases, &verdicts, &runs);
    for (verdict, (name, arguments)) in expected.iter().zip(&examples) {
        let [a, b] = arguments.each_ref().map(|text| {
            let text = text.trim_end_matches("u8").trim_end_matches("i8");
            text.to_string()
        });
        let place = format!("example {a},{b}");
        let ends = runs[name].ends.iter();
        let mut ends = ends.filter(|(at, ..)| *at == place);
        let end = ends.next();
        let is_broken = end.is_some_and(|(_, bits, end, _)| match verdict.places[..] {
            [Place::Call(_)] => end == "decreases",
            _ => verdict
                .places
                .iter()
                .any(|place| Case::seen(*bits, *place).1),
        });
        if !is_broken {
            let case = cases.iter().find(|case| case.name == *name).unwrap();
            wrong.push(format!("{verdict:?}: {end:?}\n    {}", case.real()));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    let of_solver = |it: &Verdict| {
        it.message.contains("solver") || matches!(it.code.as_str(), "E4012" | "E4013")
    };
    let of_solver = verdicts.into_iter().filter(of_solver).collect::<Vec<_>>();
    let least = [
        ("E4005", "loop", 5),
        ("E4005", "call", 5),
        ("E4012", "loop", 20),
        ("E4013", "loop", 10),
        ("E4013", "call", 20),
    ];
    assert_counts(&of_solver, &least);
}

/// The walk reads a function with one expression inside of its caller. A `return` in it is
/// a way back to the caller too, and a `RefMut` in it can change a name of it.
#[test]
fn a_small_function_in_its_caller_does_what_it_does_alone() {
    let cases = [
        ("if n > 0 { return 5 } else { 0 }", "n <= 0"),
        ("if n > 0 { return 5; }; 0", "n <= 0"),
        ("match n { 0 => 0, _ => return 5 }", "n == 0"),
        ("1 + (if n > 0 { return 5 } else { 0 })", "x == 1"),
        (
            "if n > 0 { if n > 3 { return 5 } else { return 6 } } else { 0 }",
            "x == 0",
        ),
        ("if n > 0 { return small0(n) } else { 0 }", "x == 0"),
        ("loop { if n > 0 { return 5; }; break 0; }", "x == 0"),
        ("let mut a = n; set(&mut a); a", "x == n"),
        ("let mut a = One { v: n }; set(&mut a.v); a.v", "x == n"),
        (
            "let mut a = n; set(&mut a); a = 5; set(&mut a); a",
            "x == 5",
        ),
        ("let mut a = n; if n > 0 { set(&mut a); }; a", "x == n"),
    ];
    let mut source = "import std.io;\nimport std.panic;\nstruct One { v: Int }\n\
                      fn set(place: RefMut[Int]) -> () { *place = 100; }\n"
        .to_string();
    let mut calls = String::new();
    for (index, (body, invariant)) in cases.iter().enumerate() {
        writeln!(
            source,
            "fn small{index}(n: Int) -> Int {{ {{ {body} }} }}\n\
             fn f{index}(n: Int) -> Int {{ let x = small{index}(n); let mut i = 0; \
             while i < 1 invariant {invariant} {{ i += 1; }}; x }}"
        )
        .unwrap();
        writeln!(
            calls,
            "    println_str(match panic.catch(|| -> Int {{ f{index}(7) }}) {{ \
             Ok(x) => f\"{index}: {{x}}\", Err(info) => f\"{index}: {{info.message}}\" }});"
        )
        .unwrap();
    }
    source += &format!(
        "fn main() -> Int effects {{ io, panic }} capabilities {{ io }} {{\n{calls}    0\n}}\n"
    );
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("returns.liy");
    std::fs::write(&file, &source).expect("write source");
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .output();
    let output = output.expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines = stdout.lines().collect::<Vec<_>>();
    let expected = (0..cases.len()).map(|index| {
        format!("{index}: contract_violation{{kind:loop_invariant,owner:f{index}}}: loop_invariant failed in f{index}")
    });
    assert_eq!(lines, expected.collect::<Vec<_>>(), "{output:?}");
}
