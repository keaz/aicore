//! `liyana testgen`: the generated tests pass for the program and fail when somebody
//! breaks it (VERIFY-T12, #496).

use std::fs;
use std::path::Path;
use std::process::Command;

use liyana::driver::has_errors;
use liyana::test_harness::HarnessMode;
use liyana::testgen::{TestgenArtifact, TestgenResponse, TestgenStrategy};
use tempfile::{tempdir, TempDir};

mod support;

use support::library::attr_test_runner::run_attribute_tests;
use support::library::driver::{build, run_frontend};
use support::library::formatter::format_source;
use support::library::property_test_runner::run_property_tests;
use support::library::test_harness::run_harness;
use support::library::testgen::generate;

/// A part of a program, a target in it, and changes that make the target wrong.
struct Target {
    strategy: TestgenStrategy,
    name: &'static str,
    code: &'static str,
    /// The text to change, and the new text. A `requires` clause is no mutant to remove
    /// when a call without it breaks another clause: it panics too.
    mutants: &'static [(&'static str, &'static str)],
}

const TARGETS: &[Target] = &[
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function withdraw",
        code: "struct Account { balance: Int, limit: Int } invariant balance >= 0
impl Account {
    fn withdraw(self, amount: Int) -> Int requires amount > 0 && amount <= self.balance
        ensures result >= 0 && result < self.balance { self.balance - amount }
    fn deposit(&mut self, extra: Int) -> () requires extra > 0 && extra < self.limit
        ensures self.balance >= extra { self.balance += extra; }
}",
        mutants: &[
            ("{ self.balance - amount }", "{ self.balance - amount - 1 }"),
            ("{ self.balance - amount }", "{ self.balance }"),
            ("amount <= self.balance", "amount < self.balance"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function put",
        code: "struct Shelf { used: Int, size: Int } invariant used >= 0 && used <= size
impl Shelf {
    fn put(&mut self, count: Int) -> Int requires count >= 0 && self.used + count <= self.size
        ensures result == self.size - self.used { self.used += count; self.size - self.used }
}",
        mutants: &[
            ("; self.size - self.used }", "; self.size - count }"),
            ("; self.size - self.used }", "; self.size - self.used + 1 }"),
            ("self.used + count <= self.size", "self.used + count < self.size"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function pay",
        code: "struct Purse { coins: Int, spent: Int } invariant coins >= 0
impl Purse {
    fn pay(&mut self, old_1: Int) -> Int requires old_1 > 0 && old_1 <= self.coins
        ensures self.coins == old(self.coins) - old_1 && old(self.spent) == result
        ensures self.spent == old(self.spent + old_1) {
        let before = self.spent;
        self.coins -= old_1;
        self.spent += old_1;
        before
    }
}",
        mutants: &[
            ("self.coins -= old_1", "self.coins = 0"),
            ("self.spent += old_1", "self.spent = old_1"),
            ("        before\n", "        self.spent\n"),
            ("        before\n", "        before + 1\n"),
            ("old_1 <= self.coins", "old_1 < self.coins"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function sum",
        code: "fn sum(n: Int) -> Int requires n >= 0 && n <= 9
    ensures result * 2 == n * (n + 1) ensures forall i in 0..=n { i <= result }
    decreases n { if n == 0 { 0 } else { n + sum(n - 1) } }",
        mutants: &[
            ("{ 0 } else", "{ 1 } else"),
            ("n + sum", "1 + sum"),
            ("&& n <= 9", "&& n < 9"),
            ("sum(n - 1)", "sum(n - 2)"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function ten",
        code: "fn ten(n: Int) -> Int requires n >= 0 ensures result >= n && result >= 10 {
    let mut i = n;
    while i < 10 invariant i >= n decreases 10 - i { i += 1; }
    i
}",
        mutants: &[
            ("while i < 10", "while i < 9"),
            ("    i\n}", "    i - 1\n}"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function clamp",
        code: "fn clamp(n: Int, low: Int, high: Int) -> Int requires low <= high
    ensures result >= low && result <= high && (n < low || n > high || result == n) {
    if n < low { low } else if n > high { high } else { n }
}",
        mutants: &[
            ("if n < low { low }", "if n < low { n }"),
            ("{ high } else { n }", "{ n } else { n }"),
            ("else { n }", "else { low }"),
            ("n > high { high }", "n >= high { high - 1 }"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function larger",
        code: "fn larger(a: Int32, b: Int32) -> Int32
    ensures result >= a && result >= b && (result == a || result == b) {
    if a > b { a } else { b }
}",
        mutants: &[
            ("if a > b", "if a < b"),
            ("{ a } else", "{ b } else"),
            ("else { b }", "else { a }"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function percent",
        code: "fn percent(part: Int, whole: Int) -> Int requires part >= 0 && whole > 0 && part <= whole
    ensures result >= 0 && result <= 100 { part * 100 / whole }",
        mutants: &[
            ("part * 100", "part * 101"),
            ("part * 100", "(part - 1) * 100"),
            ("&& whole > 0", "&& whole > 1"),
            ("part <= whole", "part < whole"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function fee",
        code: "fn fee(price: Int) -> Int requires price >= 0
    ensures (price >= 100 || result == 0) && (price < 100 || result > 0) {
    if price < 100 { 0 } else { price / 100 }
}",
        mutants: &[
            ("if price < 100", "if price <= 100"),
            ("price / 100", "price % 100"),
            ("price / 100", "price / 101"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function room",
        code: "const SEATS: Int = 12;
fn is_count(n: Int) -> Bool { n >= 0 }
fn room(first: Int, second: Int) -> Int
    requires is_count(first) && is_count(second) && first + 2 * second <= SEATS
    ensures is_count(result) { SEATS - first - 2 * second }",
        mutants: &[
            ("{ SEATS - first", "{ SEATS - 1 - first"),
            ("- first - 2", "- first - 3"),
            ("is_count(first) && is_count(second)", "is_count(second)"),
            ("second <= SEATS\n", "second < SEATS\n"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function debt",
        code: "fn debt(balance: Int) -> Int requires balance <= 0
    ensures result == 0 - balance { 0 - balance }",
        mutants: &[
            ("{ 0 - balance }", "{ balance }"),
            ("{ 0 - balance }", "{ 0 }"),
            ("balance <= 0", "balance < 0"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function top",
        code: "fn top(a: Int128) -> Int128
    requires a >= 0i128 && 170141183460469231731687303715884105727i128 - a >= 0i128 && a != 5i128
    ensures result == a { a }",
        mutants: &[
            ("a >= 0i128 && 17", "a > 0i128 && 17"),
            ("- a >= 0i128", "- a > 0i128"),
            ("a != 5i128", "a != 6i128"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function low",
        code: "fn low(a: Int128) -> Int128
    requires a <= 0i128 && a - 170141183460469231731687303715884105727i128 <= 0i128
    ensures result == a { a }",
        mutants: &[
            ("a <= 0i128 &&", "a < 0i128 &&"),
            ("a <= 0i128 &&", "a <= 1i128 &&"),
            ("{ a }", "{ 0i128 - a }"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function huge",
        code: "fn huge(a: UInt128, b: UInt128) -> UInt128
    requires a >= 340282366920938463463374607431768211455u128 || b >= 3u128
    ensures result == a { a }",
        mutants: &[
            ("a >= 340282366920938463463374607431768211455u128", "a >= 340282366920938463463374607431768211454u128"),
            ("b >= 3u128", "b >= 2u128"),
            ("b >= 3u128", "b > 3u128"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function label_width",
        code: "fn label_width(name: String, gap: Int) -> Int
    requires string.len(name) > 0 && string.len(name) <= 20 && gap >= 0
    ensures result >= gap && result - 2 * gap == string.len(name) {
    string.len(name) + 2 * gap
}",
        mutants: &[
            ("{\n    string.len(name) + 2", "{\n    string.len(name) + 3"),
            ("string.len(name) > 0", "string.len(name) > 1"),
            ("string.len(name) > 0", "string.len(name) >= 0"),
            ("string.len(name) <= 20", "string.len(name) < 20"),
            ("string.len(name) <= 20", "string.len(name) <= 21"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function is_root",
        code: "fn is_root(name: String) -> Bool ensures result == (name == \"ro\\\"ot\") {
    let is_equal = name == \"ro\\\"ot\";
    is_equal
}",
        mutants: &[
            ("let is_equal = name == \"ro\\\"ot\"", "let is_equal = name == \"root\""),
            ("let is_equal = name ==", "let is_equal = name !="),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function count",
        code: "fn count(times: Int) -> Int requires times >= 0 && times <= 50 ensures result == times {
    let mut done = 0;
    while done < times { done += 1; }
    done
}",
        mutants: &[
            ("done < times", "done <= times"),
            ("let mut done = 0", "let mut done = 1"),
            ("done += 1", "done += 2"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function half",
        code: "fn half(n: Int) -> Option[Int]
    ensures match result { Some(it) => it * 2 == n, None => n % 2 != 0 } {
    if n % 2 == 0 { Some(n / 2) } else { None }
}",
        mutants: &[
            ("Some(n / 2)", "Some(n)"),
            ("else { None }", "else { Some(n / 2) }"),
            ("if n % 2 == 0 { Some(n / 2) }", "if n % 2 == 0 { None }"),
        ],
    },
    Target {
        strategy: TestgenStrategy::ExhaustiveMatch,
        name: "function fare",
        code: "fn fare(kind: String, days: Int) -> Int requires days > 0
    ensures (kind != \"child\" || result == 0) && (kind == \"child\" || result >= 5 * days) {
    match kind { \"child\" => 0, \"adult\" => 5 * days, _ => 9 * days }
}",
        mutants: &[
            ("{ \"child\" => 0", "{ \"child\" => 1"),
            ("\"adult\" => 5", "\"adult\" => 4"),
            ("_ => 9", "_ => 2"),
        ],
    },
    Target {
        strategy: TestgenStrategy::ExhaustiveMatch,
        name: "function price",
        code: "enum Ticket { Child, Adult(Int), Group(Int, Int) }
fn price(ticket: Ticket) -> Int
    ensures match ticket {
        Child => result == 5,
        Adult(age) => result == 20 || age >= 65 && result == 15,
        Group(count, each) => result == count * each,
    } {
    match ticket {
        Child => 5,
        Adult(age) if age >= 65 => 15,
        Adult(_) => 20,
        Group(count, each) => count * each,
    }
}",
        mutants: &[
            ("Child => 5,", "Child => 6,"),
            ("=> 15,\n        Adult(_)", "=> 16,\n        Adult(_)"),
            ("Adult(_) => 20", "Adult(_) => 15"),
            ("=> count * each,\n    }\n}", "=> count + each + 1,\n    }\n}"),
        ],
    },
    Target {
        strategy: TestgenStrategy::ExhaustiveMatch,
        name: "function grade",
        code: "fn grade(points: Int) -> Int
    ensures (points != 0 || result == 1) && (points < 3 || points > 9 || result == 3)
        && (points <= 9 || result == 4) && result != 7 {
    match points {
        0 => 1,
        1 | 2 => 2,
        3..=9 => 3,
        _ if points > 0 => 4,
        _ => 0,
    }
}",
        mutants: &[
            ("0 => 1", "0 => 2"),
            ("1 | 2 => 2", "1 | 2 => 7"),
            ("3..=9 => 3", "3..=9 => 4"),
            ("points > 0 => 4", "points > 0 => 3"),
            ("_ => 0", "_ => 7"),
        ],
    },
    Target {
        strategy: TestgenStrategy::InvariantViolation,
        name: "struct Range",
        code: "struct Range { low: Int, high: Int } invariant low >= 0 && low <= high",
        mutants: &[
            ("low <= high", "low < high"),
            ("low <= high", "low <= high + 1"),
            ("low >= 0", "low > 0"),
            ("low >= 0 && ", ""),
            (" invariant low >= 0 && low <= high", ""),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function angle",
        code: "fn angle(x: Float) -> Float requires x >= -1.0 && x <= 1.0
    ensures result == x || result == 0.5 { if x == 0.25 { 0.5 } else { x } }",
        mutants: &[
            ("x <= 1.0", "x < 1.0"),
            ("x >= -1.0", "x > -1.0"),
            ("x <= 1.0", "x <= 1.0000000000000002"),
            ("else { x }", "else { x * 1.0000000000000002 }"),
            ("{ 0.5 }", "{ 0.75 }"),
        ],
    },
    Target {
        strategy: TestgenStrategy::Boundary,
        name: "function rest",
        code: "const FULL: Float32 = 0.3;
struct Tank { level: Float32 } invariant level >= 0.0
impl Tank {
    fn rest(self, more: Float32) -> Float32 requires more > 0.0 && self.level + more <= FULL
        ensures result >= 0.0 { FULL - (self.level + more) }
}",
        mutants: &[
            ("self.level + more <= FULL", "self.level + more < FULL"),
            ("more > 0.0", "more >= 0.0"),
            ("(self.level + more) }", "(self.level + more * 1.01) }"),
        ],
    },
    Target {
        strategy: TestgenStrategy::InvariantViolation,
        name: "struct Share",
        code: "struct Share { part: Float, count: Int } invariant part * 3.0 <= 1.0 && count >= 0",
        mutants: &[
            ("part * 3.0 <= 1.0", "part * 3.0 < 1.0"),
            ("part * 3.0 <= 1.0", "part * 3.0 <= 1.0000000000000002"),
            ("part * 3.0 <= 1.0 && ", ""),
        ],
    },
];

const IMPORTS: &str =
    "import std.concurrent;\nimport std.io;\nimport std.string;\nimport std.testing;\n";

const ATTEMPT: &str = "fn same[T](value: T) -> T { value }
fn attempt(name: String, work: Fn() -> Int effects { panic }) -> () \
effects { io, concurrency } capabilities { io, concurrency } {
    match join_value(spawn(work)) {
        Ok(_) => println_str(f\"{name} ends\"),
        Err(_) => println_str(f\"{name} panics\"),
    }
}
";

/// A project with one file.
fn project(source: &str) -> TempDir {
    let project = tempdir().expect("tempdir");
    write(
        project.path(),
        "liyana.toml",
        "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\n",
    );
    write(project.path(), "src/main.liy", source);
    project
}

fn write(project: &Path, file: &str, text: &str) {
    let path = project.join(file);
    fs::create_dir_all(path.parent().expect("parent")).expect("create folder");
    fs::write(path, text).expect("write file");
}

fn words(target: &str) -> Vec<String> {
    target.split(' ').map(str::to_string).collect()
}

fn generated(project: &Path, strategy: TestgenStrategy, target: &str) -> TestgenResponse {
    let response = generate(project, strategy, &words(target), 7, None, false);
    response.unwrap_or_else(|error| panic!("{target}: {error}"))
}

fn error(project: &Path, strategy: TestgenStrategy, target: &str, folder: Option<&str>) -> String {
    let folder = folder.map(Path::new);
    match generate(project, strategy, &words(target), 7, folder, false) {
        Ok(response) => panic!("{target}: {response:#?}"),
        Err(error) => error.to_string(),
    }
}

fn only_artifact(response: &TestgenResponse) -> &TestgenArtifact {
    let [artifact] = response.artifacts.as_slice() else {
        panic!("{response:#?}");
    };
    artifact
}

/// The names of the tests in `content`, and whether each one expects a panic.
fn tests_in(content: &str) -> Vec<(String, bool)> {
    let mut expects_panic = false;
    let mut tests = Vec::new();
    for line in content.lines() {
        match line.strip_prefix("fn ") {
            Some(rest) => {
                let name = rest.split('(').next().expect("a name");
                tests.push((name.to_string(), expects_panic));
                expects_panic = false;
            }
            None => expects_panic |= line == "#[should_panic]",
        }
    }
    tests
}

/// `content` with each number of a value in a call of `same`. Without the attribute
/// `#[should_panic]`, the compiler does not let a function break a contract with a
/// number that it knows.
fn hidden(content: &str) -> String {
    let lines = content.lines().map(|line| {
        let is_value = line.starts_with("    let ") || line.starts_with("    value.");
        let mut text = String::new();
        let mut number = String::new();
        let mut is_in_text = false;
        for next in line.chars().chain(['\n']) {
            let is_in_name =
                text.ends_with(|last: char| last.is_alphanumeric() || last == '_' || last == '.');
            is_in_text ^= next == '"' && !text.ends_with('\\');
            let is_of_float = !number.is_empty() && matches!(next, '.' | 'e');
            let is_of_number = next.is_ascii_digit() || next == '-' || is_of_float;
            if is_value && !is_in_text && !is_in_name && is_of_number {
                number.push(next);
                continue;
            }
            if !number.is_empty() {
                text.push_str(&format!("same({})", std::mem::take(&mut number)));
            }
            text.push(next);
        }
        text
    });
    lines.collect()
}

/// The tests of `content` that fail in a program with `code`. One program runs them
/// all, and so many mutants need only one program for each round.
fn failing(code: &str, content: &str) -> Vec<String> {
    let tests = tests_in(content);
    let runs = tests
        .iter()
        .map(|(name, _)| format!("    attempt(\"{name}\", || -> Int {{ {name}(); 0 }});\n"));
    let functions = hidden(content).replace("#[test]\n", "");
    let source = format!(
        "{IMPORTS}{code}\n{functions}\n{ATTEMPT}\
         fn main() -> Int effects {{ io, concurrency, panic }} capabilities {{ io, concurrency }} {{\n{}    0\n}}\n",
        runs.collect::<String>()
    );
    let folder = tempdir().expect("tempdir");
    let file = folder.path().join("main.liy");
    fs::write(&file, source.replace("#[should_panic]\n", "")).expect("write program");
    let front = run_frontend(&file).expect("front end");
    assert!(
        !has_errors(&front.diagnostics),
        "{source}\n{:#?}",
        front.diagnostics
    );
    let program = folder.path().join("program");
    build(&file, &program).expect("build");
    let output = Command::new(program).output().expect("run");
    let output = String::from_utf8_lossy(&output.stdout);
    let failing = tests.into_iter().filter(|(name, expects_panic)| {
        let wanted = match expects_panic {
            true => format!("{name} panics"),
            false => format!("{name} ends"),
        };
        !output.lines().any(|line| line == wanted)
    });
    failing.map(|(name, _)| name).collect()
}

#[test]
fn the_tests_fail_when_somebody_breaks_the_program() {
    let code = |target: &Target| target.code.to_string();
    let all = TARGETS.iter().map(code).collect::<Vec<_>>();
    let project = project(&format!("{IMPORTS}{}\n", all.join("\n")));
    let responses = TARGETS
        .iter()
        .map(|target| generated(project.path(), target.strategy, target.name));
    let responses = responses.collect::<Vec<_>>();
    let contents = responses.iter().map(|response| {
        assert_eq!(only_artifact(response).kind, "module-tests");
        assert_eq!(only_artifact(response).path_hint, "src/main.liy");
        only_artifact(response).content.as_str()
    });
    let contents = contents.collect::<Vec<_>>();
    let tests = contents.join("\n");
    assert_eq!(
        failing(&all.join("\n"), &tests),
        Vec::<String>::new(),
        "{tests}"
    );

    // One program has the mutant with the same number of each target.
    let rounds = TARGETS.iter().map(|target| target.mutants.len()).max();
    for round in 0..rounds.expect("a target") {
        let mutated = TARGETS
            .iter()
            .map(|target| match target.mutants.get(round) {
                Some((old, new)) => {
                    assert!(target.code.contains(old), "{}: {old}", target.name);
                    target.code.replacen(old, new, 1)
                }
                None => target.code.to_string(),
            });
        let failing = failing(&mutated.collect::<Vec<_>>().join("\n"), &tests);
        for (target, content) in TARGETS.iter().zip(&contents) {
            let own = tests_in(content);
            let is_found = own.iter().any(|(name, _)| failing.contains(name));
            let mutant = target.mutants.get(round);
            assert_eq!(
                is_found,
                mutant.is_some(),
                "{} {mutant:?}\n{content}",
                target.name
            );
        }
    }
}

const SIGNALS: &str = "module shop.signals;

import std.io;

pub(crate) enum Light {
    Red,
    Blinking(Int),
    Crossing(Int, Bool),
}

pub(crate) struct Window {
    pub(crate) from: Int,
    pub(crate) to: Int,
} invariant from < to

pub(crate) fn emit(n: Int) -> Int effects { io } capabilities { io } requires n > 0 ensures result >= n {
    print_int(n);
    n
}

pub(crate) fn wait(light: Light) -> Int ensures result >= 0 {
    match light {
        Red => 30,
        Blinking(seconds) => if seconds > 0 { seconds } else { 0 },
        Crossing(_, is_open) => if is_open { 0 } else { 60 },
    }
}
";

/// The files of the tests of `project` with at least one failure.
fn failing_files(project: &Path) -> Vec<String> {
    let fixtures = run_harness(project, HarnessMode::All).expect("run the fixtures");
    let tests = run_attribute_tests(project, None, 0).expect("run the tests");
    let properties = run_property_tests(project, None, 0).expect("run the properties");
    assert_ne!(tests.total + properties.total, 0);
    let cases = fixtures.cases.iter().chain(&tests.cases);
    let cases = cases.chain(&properties.cases);
    let files = cases.filter(|case| !case.passed).map(|case| {
        let file = Path::new(&case.file).file_stem().expect("a file name");
        // The case of an attribute test has the name of the function too.
        let name = file.to_string_lossy();
        name.split("::").next().unwrap_or_default().to_string()
    });
    let mut files = files.collect::<Vec<_>>();
    files.sort();
    files.dedup();
    files
}

#[test]
fn each_strategy_writes_files_that_fail_when_somebody_breaks_the_program() {
    let project = project("import std.io;\nfn main() -> Int { 0 }\n");
    write(project.path(), "src/signals.liy", SIGNALS);
    for (strategy, target) in [
        (TestgenStrategy::Boundary, "function emit"),
        (TestgenStrategy::ExhaustiveMatch, "function wait"),
        (TestgenStrategy::ExhaustiveMatch, "enum Light"),
        (TestgenStrategy::InvariantViolation, "struct Window"),
        (TestgenStrategy::EffectCoverage, "function emit"),
    ] {
        let here = Some(Path::new("."));
        let response = generate(project.path(), strategy, &words(target), 7, here, false);
        let response = response.unwrap_or_else(|error| panic!("{target}: {error}"));
        for artifact in &response.artifacts {
            let content = &artifact.content;
            assert_eq!(artifact.written_path.as_ref(), Some(&artifact.path_hint));
            assert!(content.contains("import shop.signals;"), "{content}");
            assert!(!content.contains("assert(true)"), "{content}");
            let formatted = format_source(content, "test.liy").expect("format");
            assert_eq!(&formatted, content);
        }
    }
    assert_eq!(failing_files(project.path()), Vec::<String>::new());

    let changed = [
        (
            "    print_int(n);\n    n\n",
            "    print_int(n);\n    n - 1\n",
        ),
        ("Red => 30", "Red => -30"),
        ("invariant from < to", "invariant from <= to"),
    ];
    let mut source = SIGNALS.to_string();
    for (old, new) in changed {
        assert!(source.contains(old), "{old}");
        source = source.replace(old, new);
    }
    write(project.path(), "src/signals.liy", &source);
    assert_eq!(
        failing_files(project.path()),
        [
            "boundary_emit",
            "effect_emit_declared",
            "exhaustive_wait",
            "invariant_window"
        ]
    );

    // A new variant needs a new test, and a function without effects needs no fixture.
    let source = SIGNALS
        .replace("    Red,\n", "    Red,\n    Off,\n")
        .replace("Red => 30", "Red | Off => 30")
        .replace("effects { io } capabilities { io } ", "")
        .replace("    print_int(n);\n", "");
    write(project.path(), "src/signals.liy", &source);
    assert_eq!(
        failing_files(project.path()),
        ["effect_emit_missing_effect", "exhaustive_light"]
    );
}

/// A clause that a method has from its trait: the text is not in the file of the method. And
/// two types can have a method with one name.
#[test]
fn a_method_can_have_its_contract_from_a_trait_in_another_file() {
    let main = "import std.testing;
import shop.names;
struct Till { sum: Int } invariant sum >= 0
struct Bag { size: Int } invariant size >= 0
impl Take[Till] { fn take(self: Till, by: Int) -> Int { self.sum + by } }
impl Take[Bag] { fn take(self: Bag, by: Int) -> Int { self.size + by + 1 } }
fn main() -> Int { 0 }
";
    let names = "module shop.names;
const A_CONSTANT_THAT_MAKES_THE_PLACES_IN_THE_TWO_FILES_DIFFERENT: Int = 1;
pub trait Take[T] {
    fn take(self: T, amount: Int) -> Int requires amount > 2 && amount < 9
        ensures result >= amount && old(amount) == amount;
}
";
    let shop = project(main);
    write(shop.path(), "src/names.liy", names);
    let wrong = error(
        shop.path(),
        TestgenStrategy::Boundary,
        "function take",
        None,
    );
    assert!(wrong.contains("function Till::take"), "{wrong}");
    assert!(wrong.contains("function Bag::take"), "{wrong}");
    let declared = error(
        shop.path(),
        TestgenStrategy::Boundary,
        "function Take::take",
        None,
    );
    assert!(declared.contains("a method of a trait"), "{declared}");

    let mut content = String::new();
    for name in ["function Till::take", "function Bag::take"] {
        let response = generated(shop.path(), TestgenStrategy::Boundary, name);
        content += &only_artifact(&response).content;
        content += "\n";
    }
    for text in [
        "// The edge of `by < 9`: 8 and 9.",
        "let this: Bag = ",
        "assert(result >= by && old_1 == by);",
    ] {
        assert!(content.contains(text), "{text}: {content}");
    }
    write(shop.path(), "src/main.liy", &format!("{main}\n{content}"));
    assert_eq!(failing_files(shop.path()), Vec::<String>::new());
    let changed = main.replace("self.sum + by", "self.sum - by");
    write(
        shop.path(),
        "src/main.liy",
        &format!("{changed}\n{content}"),
    );
    assert_eq!(failing_files(shop.path()), ["main"]);
}

const PRICES: &str = "module shop.prices;

import std.vec;

const LIMIT: Int = 1000;

#[derive(Debug, Arbitrary)]
pub(crate) struct Order { pub(crate) count: UInt8, is_open: Bool }

impl Order {
    pub(crate) fn add(&mut self, count: UInt8) -> Int requires count == 1u8 || count == 5u8
        ensures self.count >= count && result <= 255 {
        self.count = if self.count > 200u8 { count } else { self.count + count };
        self.count as Int
    }
}

pub(crate) fn half(n: Int) -> Int requires n >= -20 && n <= LIMIT requires n != 7
    ensures n < 0 || result * 2 <= n && result * 2 + 1 >= n { n / 2 }

pub(crate) fn letter(kind: Char, part: Float, is_on: Bool, orders: Ref[Vec[Order]]) -> Int
    requires kind >= 'a' && kind <= 'z' && !is_on && 0.5 < part ensures result > 0 && !is_on {
    if kind < 'a' || kind > 'z' || part <= 0.5 { 0 } else { orders.len() + 1 }
}

fn hidden(n: Int) -> Int requires n > 100000 ensures result == n - 1 { n - 1 }
";

/// Each value of a property is one that `requires` accepts, and all of them reach the call.
#[test]
fn a_property_calls_the_function_with_random_accepted_arguments() {
    use TestgenStrategy::Property;
    let shop = project("import std.vec;\nfn main() -> Int { 0 }\n");
    write(shop.path(), "src/prices.liy", PRICES);
    let here = Some(Path::new("."));
    for (name, types) in [
        (
            "function half",
            "type TestedHalfN = Int where self >= -20 && self <= LIMIT && self != 7;\n",
        ),
        (
            "function add",
            "type TestedOrderAddCount = UInt8 where self == 1 || self == 5;\n",
        ),
        (
            "function letter",
            "type TestedLetterKind = Char where self >= 'a' && self <= 'z';\n
type TestedLetterPart = Float64 where 0.5 < self;\n
type TestedLetterIsOn = Bool where !self;\n",
        ),
    ] {
        let response = generate(shop.path(), Property, &words(name), 7, here, false);
        let response = response.unwrap_or_else(|error| panic!("{name}: {error}"));
        let content = &only_artifact(&response).content;
        assert!(content.contains(types), "{types}: {content}");
        assert!(content.contains("#[property]\nfn test_"), "{content}");
        assert_eq!(response.notes, Vec::<String>::new());
        let formatted = format_source(content, "test.liy").expect("format");
        assert_eq!(&formatted, content);
    }
    let response = generated(shop.path(), Property, "function hidden");
    let artifact = only_artifact(&response);
    assert_eq!(artifact.kind, "module-tests");
    assert_eq!(artifact.path_hint, "src/prices.liy");
    let with_tests = |source: &str| {
        let source = source.replacen('\n', "\nimport std.testing;\n", 1);
        write(
            shop.path(),
            "src/prices.liy",
            &format!("{source}\n{}", artifact.content),
        );
    };
    with_tests(PRICES);
    assert_eq!(failing_files(shop.path()), Vec::<String>::new());
    // The tests are in the file now, and the result is the same.
    let again = generated(shop.path(), Property, "function hidden");
    assert_eq!(only_artifact(&again).content, artifact.content);

    let changed = [
        ("{ n / 2 }", "{ if n * n > 90000 { 0 } else { n / 2 } }"),
        ("{ count } else", "{ 0u8 } else"),
        ("part <= 0.5 {", "part <= 0.5 || orders.len() > 6 {"),
        ("{ n - 1 }", "{ if n % 2 == 0 { n } else { n - 1 } }"),
    ];
    let mut source = PRICES.to_string();
    for (old, new) in changed {
        assert_eq!(source.matches(old).count(), 1, "{old}");
        source = source.replace(old, new);
    }
    with_tests(&source);
    assert_eq!(
        failing_files(shop.path()),
        [
            "prices",
            "property_half",
            "property_letter",
            "property_order_add"
        ]
    );
    let response = generated(shop.path(), Property, "function half");
    let notes = response.notes.join("\n");
    assert!(notes.contains("can fail now, because `half`"), "{notes}");
}

#[test]
fn there_is_no_property_when_it_would_have_to_refuse_values() {
    use TestgenStrategy::Property;
    let project = project(
        "import std.string;
struct Plain { n: Int }
type Port = Int where 1 <= self && self <= 65535;
fn both(a: Int, b: Int) -> Int requires a >= 0 && a <= b { b - a }
fn even(n: Int) -> Int requires n > 0 && n % 2 == 0 { n }
fn named(name: String) -> Int requires string.len(name) > 0 { 1 }
fn plain(plain: Plain) -> Int { plain.n }
fn high(port: Port) -> Int requires port > 1024 { 1 }
fn nothing() -> Int { 1 }
fn call(work: Fn(Int) -> Int) -> Int { work(1) }
async fn later(n: Int) -> Int requires n > 0 { n }
fn main() -> Int { 0 }
",
    );
    for (target, expected) in [
        ("function both", "`a <= b` limits `a` and `b` together"),
        (
            "function even",
            "`n % 2 == 0` does more than compare `n` with constants",
        ),
        ("function named", "limits `name` of the type `String`"),
        ("function plain", "write `#[derive(Arbitrary)]`"),
        ("function high", "limits `port` of the type `Port`"),
        ("function nothing", "has no parameters"),
        ("function call", "does not implement 'Arbitrary'"),
        ("function later", "`async`"),
        ("struct Plain", "requires a function target"),
    ] {
        let error = error(project.path(), Property, target, None);
        assert!(error.contains(expected), "{target}: {error}");
    }
}

/// The first and the last value of a condition are arguments of a function, and values for
/// the tests of the type.
#[test]
fn a_condition_of_a_type_gives_edges() {
    use TestgenStrategy::{Boundary, InvariantViolation};
    let code = "type Port = Int where 1 <= self && self <= 65535;
newtype Percent = pub Int where 0 <= self && self <= 100;
fn next(port: Port) -> Int ensures result > port { port + 1 }
fn rest(part: Percent) -> Percent { Percent(100 - part.0) }
";
    let shop = project(&format!("{code}fn main() -> Int {{ 0 }}\n"));
    for (strategy, target, values, broken) in [
        (
            Boundary,
            "function next",
            &["Port(1)", "Port(65535)"][..],
            ("port + 1 }", "port }"),
        ),
        (
            InvariantViolation,
            "type Port",
            &["Port(0)", "Port(1)", "Port(65535)", "Port(65536)"],
            ("1 <= self", "0 <= self"),
        ),
        (
            InvariantViolation,
            "newtype Percent",
            &["Percent(-1)", "Percent(0)", "Percent(100)", "Percent(101)"],
            ("self <= 100", "self <= 99"),
        ),
    ] {
        let response = generated(shop.path(), strategy, target);
        let content = &only_artifact(&response).content;
        for value in values {
            assert!(content.contains(value), "{value}: {content}");
        }
        assert_eq!(failing(code, content), Vec::<String>::new(), "{content}");
        let changed = code.replacen(broken.0, broken.1, 1);
        assert!(!failing(&changed, content).is_empty(), "{content}");
    }
    let response = generated(shop.path(), Boundary, "function rest");
    let content = &only_artifact(&response).content;
    assert!(content.contains("Percent(0)") && content.contains("Percent(100)"));
}

#[test]
fn a_test_that_fails_now_says_that_the_function_is_wrong() {
    let project = project(
        "import std.testing;
fn next(n: Int) -> Int requires n >= 0 && n <= 10 ensures result > n && result <= 10 { n + 1 }
fn divide(a: Int, b: Int) -> Int { a / b }
",
    );
    let response = generated(project.path(), TestgenStrategy::Boundary, "function next");
    let content = &only_artifact(&response).content;
    assert!(content.contains("let n: Int = 10;"), "{content}");
    let notes = response.notes.join("\n");
    assert!(
        notes.contains(
            "fails now, because `next` is wrong today: `result > n && result <= 10` is false for `n = 10`"
        ),
        "{notes}"
    );
    assert!(
        notes.contains("Change the function and not the test"),
        "{notes}"
    );
    assert!(failing(
        "fn next(n: Int) -> Int requires n >= 0 && n <= 10 ensures result > n && result <= 10 { n + 1 }",
        content
    )
    .iter()
    .any(|name| notes.contains(name.as_str())));
}

#[test]
fn the_tests_for_a_range_of_floats_are_at_its_ends() {
    for (ty, below, above) in [
        ("Float", "-1.0000000000000002", "1.0000000000000002"),
        ("Float32", "-1.0000001", "1.0000001"),
    ] {
        let code = format!(
            "fn asin(x: {ty}) -> {ty} requires x >= -1.0 && x <= 1.0 ensures result == x {{ x }}\n"
        );
        let project = project(&format!("import std.testing;\n{code}"));
        let response = generated(project.path(), TestgenStrategy::Boundary, "function asin");
        assert_eq!(response.notes, Vec::<String>::new());
        let content = &only_artifact(&response).content;
        let values = content.lines().filter_map(|line| line.split("= ").nth(1));
        let values = values.filter_map(|value| value.strip_suffix(';'));
        let values = values.filter(|value| value.ends_with(|last: char| last.is_ascii_digit()));
        let panics = tests_in(content).into_iter().map(|(_, panics)| panics);
        let tests = values.zip(panics).collect::<Vec<_>>();
        assert_eq!(
            tests,
            [
                (below, true),
                ("-1.0", false),
                ("1.0", false),
                (above, true)
            ],
            "{content}"
        );
        assert_eq!(failing(&code, content), Vec::<String>::new(), "{content}");
    }
}

#[test]
fn a_test_shows_that_a_sum_of_floats_is_rounded() {
    let code = "fn more(x: Float) -> Float requires x > 0.0 ensures result > x { x + 1.0 }";
    let project = project(&format!("import std.testing;\n{code}\n"));
    let response = generated(project.path(), TestgenStrategy::Boundary, "function more");
    let notes = response.notes.join("\n");
    assert!(notes.contains("`result > x` is false for `x = "), "{notes}");
    let failing = failing(code, &only_artifact(&response).content);
    assert!(!failing.is_empty());
    assert!(failing.iter().all(|name| notes.contains(name)), "{notes}");
}

/// The run of the compiler and the program must agree about each float.
#[test]
fn the_tests_for_random_functions_with_floats_pass() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = |count: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 33) as usize % count
    };
    let mut functions = Vec::new();
    for number in 0..40 {
        let ty = ["Float", "Float32"][next(2)];
        let conversion = ["to_f64", "to_f32"][usize::from(ty == "Float32")];
        let mut value = |depth: usize| {
            let mut text = String::new();
            for _ in 0..depth {
                let part = match next(9) {
                    0 | 1 => "x".to_string(),
                    2 | 3 => "y".to_string(),
                    4 => format!("n.{conversion}()"),
                    5 => "-x".to_string(),
                    _ => ["0.1", "3.0", "1e10", "0.0", "7.25", "2.5e-3"][next(6)].to_string(),
                };
                text = match text.is_empty() {
                    true => part,
                    false => format!("({text} {} {part})", ["+", "-", "*", "/"][next(4)]),
                };
            }
            text
        };
        let sides = [(); 6].map(|()| value(2));
        let result = value(3);
        let [a, b, c, d, e, f] = sides;
        let mut op = || ["<", "<=", ">", ">=", "==", "!="][next(6)];
        functions.push(format!(
            "fn f{number}(x: {ty}, y: {ty}, n: Int) -> Int requires {a} {} {b} || n == 3
    ensures result > 0 || {result} {} y {{ if {c} {} {d} {{ 1 }} else if {e} {} {f} {{ 0 }} else {{ 2 }} }}",
            op(),
            op(),
            op(),
            op(),
        ));
    }
    let code = functions.join("\n");
    let project = project(&format!("import std.testing;\n{code}\n"));
    let mut contents = Vec::new();
    let mut wrong = Vec::new();
    for number in 0..functions.len() {
        let target = format!("function f{number}");
        let response = generated(project.path(), TestgenStrategy::Boundary, &target);
        contents.push(only_artifact(&response).content.clone());
        // The function breaks its `ensures` clause, and the note names the test.
        let notes = response.notes.iter();
        let notes = notes.filter(|note| note.contains("fails now"));
        wrong.extend(notes.map(|note| note.split('`').nth(1).expect("a name").to_string()));
    }
    let content = contents.join("\n");
    assert!(tests_in(&content).len() > 200, "{content}");
    let mut failing = failing(&code, &content);
    failing.sort();
    wrong.sort();
    assert!(!wrong.is_empty());
    assert_eq!(failing, wrong, "{content}");
}

/// A proof that treats floats as exact numbers would leave out these checks.
#[test]
fn a_contract_with_floats_stays_a_check_at_run_time() {
    let code = "const BIG: Float = 1e16;
struct Level { at: Float } invariant at >= 0.0 || at < 0.0
fn same_again(x: Float) -> Float ensures result == result { x }
fn ordered(x: Float) -> Int requires x >= 0.0 || x < 0.0 { 1 }
fn not_less(x: Float) -> Int requires x >= 0.0 ensures !(x < 0.0) && result > 0 { 1 }
fn grows(x: Float) -> Float ensures result > x { x + 1.0 }
fn back(x: Float, y: Float) -> Float ensures result == x { x + y - y }
fn tenths(x: Float) -> Bool requires x == 0.1 ensures result { x + 0.2 == 0.3 }
fn narrow(x: Float32) -> Float32 requires x > 0.0 ensures result > 0.0 { x * x }
fn constant(n: Int) -> Int ensures BIG + n.to_f64() > BIG { n }";
    let calls = [
        "same_again(0.0 / zero)",
        "ordered(0.0 / zero)",
        "not_less(0.0 / zero)",
        "Level { at: 0.0 / zero }.at",
        "grows(1e300 + zero)",
        "back(1.0 + zero, 1e300)",
        "tenths(0.1 + zero)",
        "narrow(1e-30)",
        "constant(1)",
    ];
    let tests = calls.iter().enumerate().map(|(number, call)| {
        let lines = format!("    let zero = 0.0;\n    let _ = {call};");
        format!("#[test]\n#[should_panic]\nfn test_{number}() -> () {{\n{lines}\n}}\n")
    });
    let tests = tests.collect::<String>();
    assert_eq!(tests_in(&tests).len(), calls.len());
    assert_eq!(failing(code, &tests), Vec::<String>::new());
}

#[test]
fn a_note_names_a_test_that_may_run_for_ever() {
    let project = project(
        "module app.main;
import std.io;
pub fn spin(n: Int) -> Int requires n > 3 {
    let mut k = n;
    while k > 0 {
        if n > 5 { continue; }
        k -= 1;
    }
    k
}
pub fn wait(n: Int) -> () effects { io } capabilities { io } {
    while n == n { }
    print_int(n);
}
fn main() -> Int { 0 }
",
    );
    let response = generated(project.path(), TestgenStrategy::Boundary, "function spin");
    let content = &only_artifact(&response).content;
    let long = response.notes.iter().filter(|it| it.contains("for ever"));
    let long = long.collect::<Vec<_>>();
    assert!(!long.is_empty(), "{:?}", response.notes);
    for note in long {
        let name = note.split('`').nth(1).expect("name of the test");
        let test = content.split(&format!("fn {name}(")).nth(1).expect(name);
        let n = test.split("let n: Int = ").nth(1).expect("argument");
        let n = n.split(';').next().expect("argument");
        assert!(n.parse::<i64>().expect("number") > 5, "{note}");
        assert!(
            note.contains(&format!(
                "`spin` did not end after 20000 steps for `n = {n}`"
            )),
            "{note}"
        );
    }
    let notes = response.notes.join("\n");
    assert!(!notes.contains("cannot run all"), "{notes}");

    let response = generated(
        project.path(),
        TestgenStrategy::EffectCoverage,
        "function wait",
    );
    let notes = response.notes.join("\n");
    assert!(
        notes.contains("the `run-pass` fixture may run for ever: `wait` did not end"),
        "{notes}"
    );
}

#[test]
fn the_length_of_a_text_is_the_one_of_the_program() {
    let code = "fn width(is_wide: Bool) -> Int ensures result == 13 {
    string.len(\"h\u{e9}\\n\\\"\") + string.byte_count(if is_wide { \"\u{1f600}abc\" } else { \"seven..\" })
        + if string.is_empty(\"\") { 1 } else { 0 }
}
fn long(name: String) -> Int requires string.len(name) > 300 { string.len(name) }";
    let project = project(&format!("{IMPORTS}{code}\n"));
    let response = generated(project.path(), TestgenStrategy::Boundary, "function width");
    assert_eq!(response.notes, Vec::<String>::new());
    let content = &only_artifact(&response).content;
    assert!(content.contains("let is_wide: Bool = true;"), "{content}");
    assert!(content.contains("let is_wide: Bool = false;"), "{content}");
    assert_eq!(failing(code, content), Vec::<String>::new());

    // The texts in the tests have at most 300 bytes.
    let response = generated(project.path(), TestgenStrategy::Boundary, "function long");
    let content = &only_artifact(&response).content;
    assert!(!content.contains("_accepts_"), "{content}");
    let notes = response.notes.join("\n");
    assert!(
        notes.contains("found no arguments that all conditions accept"),
        "{notes}"
    );
}

#[test]
fn the_tests_are_the_same_for_a_seed_and_when_they_are_in_the_file() {
    let source = "import std.testing;
fn low(n: Int, m: Int) -> Int requires n >= m ensures result == m { m }
fn main() -> Int { low(2, 1) - 1 }
";
    let project = project(source);
    let first = generated(project.path(), TestgenStrategy::Boundary, "function low");
    let second = generated(project.path(), TestgenStrategy::Boundary, "function low");
    assert_eq!(first, second);

    let content = &only_artifact(&first).content;
    write(
        project.path(),
        "src/main.liy",
        &format!("{source}\n{content}"),
    );
    let again = generated(project.path(), TestgenStrategy::Boundary, "function low");
    assert_eq!(&only_artifact(&again).content, content);
    // The file has a `main`, and `liyana test` runs its tests.
    assert_eq!(failing_files(project.path()), Vec::<String>::new());
}

#[test]
fn an_error_says_why_there_are_no_tests() {
    use TestgenStrategy::{Boundary, EffectCoverage, ExhaustiveMatch, InvariantViolation};
    let project = project(
        "import std.io;
struct Plain { n: Int }
struct Never { n: Int, m: Int } invariant n > m && n < m
newtype Free = Int;
fn secret(n: Int) -> Int requires n > 0 { n }
fn never(n: Int, m: Int) -> Int requires n > m && n < m { n }
fn call(work: Fn(Int) -> Int) -> Int { work(1) }
fn plain(n: Int) -> Int { n }
async fn later(n: Int) -> Int requires n > 0 { n }
extern \"C\" fn getpid() -> Int32 effects { proc };
fn loud(n: Int) -> Int effects { io } capabilities { io } { print_int(n); n }
fn main() -> Int { 0 }
",
    );
    for (strategy, target, folder, expected) in [
        (Boundary, "struct Plain", None, "requires a function target"),
        (
            InvariantViolation,
            "function plain",
            None,
            "requires a struct target, or a type with a condition",
        ),
        (
            ExhaustiveMatch,
            "struct Plain",
            None,
            "requires a function or enum target",
        ),
        (Boundary, "function secret", Some("."), "`pub(crate)`"),
        (EffectCoverage, "function loud", None, "no `module` line"),
        (
            Boundary,
            "function call",
            None,
            "cannot make a value of the type `Fn(Int) -> Int`",
        ),
        (Boundary, "function later", None, "`async`"),
        (Boundary, "function getpid", None, "has no body"),
        (ExhaustiveMatch, "function plain", None, "has no `match`"),
        (
            InvariantViolation,
            "struct Plain",
            None,
            "does not declare an invariant",
        ),
        (
            InvariantViolation,
            "newtype Free",
            None,
            "`Free` has no condition",
        ),
        (Boundary, "function nobody", None, "nobody"),
    ] {
        let error = error(project.path(), strategy, target, folder);
        assert!(error.contains(expected), "{target}: {error}");
    }
    assert!(!project.path().join("tests").exists());

    // There are tests for the arguments that a contradiction rejects.
    for (strategy, target) in [
        (Boundary, "function never"),
        (InvariantViolation, "struct Never"),
    ] {
        let response = generated(project.path(), strategy, target);
        assert!(!only_artifact(&response).content.contains("_accepts_"));
        let notes = response.notes.join("\n");
        assert!(
            notes.contains("found no arguments that all conditions accept"),
            "{notes}"
        );
    }

    write(
        project.path(),
        "src/main.liy",
        "fn wrong(n: Int) -> Int requires n > 0 { true }\nfn main() -> Int { 0 }\n",
    );
    let error = |name| error(project.path(), Boundary, name, None);
    let wrong = error("function wrong");
    assert!(wrong.contains("liyana check"), "{wrong}");
    assert!(wrong.contains("E12"), "{wrong}");

    write(
        project.path(),
        "src/main.liy",
        "fn wrong(n: Int) -> Int { n \n",
    );
    let wrong = error("function wrong");
    assert!(wrong.contains("main.liy has errors"), "{wrong}");
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_solver_adds_the_arguments_that_break_a_contract() {
    let project = project(
        "import std.testing;
fn area(a: Int, b: Int) -> Int requires a > 1 && a <= 200 && b > 1 && b <= 200
    ensures result != 8633 { a * b }
",
    );
    let tests = |use_solver| {
        let target = words("function area");
        let strategy = TestgenStrategy::Boundary;
        generate(project.path(), strategy, &target, 7, None, use_solver).expect("tests")
    };
    assert!(tests(false)
        .notes
        .iter()
        .all(|it| !it.contains("fails now")));
    let response = tests(true);
    let notes = response.notes.join("\n");
    assert!(
        notes.contains("`result != 8633` is false for `a = "),
        "{notes}"
    );
    assert!(only_artifact(&response)
        .content
        .contains("// An example of the solver."));
}

#[test]
fn the_example_has_the_files_that_the_command_writes() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/verify/generated_tests");
    let mut files = 0;
    for (strategy, target) in [
        (TestgenStrategy::Boundary, "function sell"),
        (TestgenStrategy::Boundary, "function free_percent"),
        (TestgenStrategy::ExhaustiveMatch, "function price"),
        (TestgenStrategy::ExhaustiveMatch, "enum Guest"),
        (TestgenStrategy::InvariantViolation, "struct Hall"),
        (TestgenStrategy::EffectCoverage, "function print_free"),
        (TestgenStrategy::Property, "function free_percent"),
    ] {
        let response = generate(&project, strategy, &words(target), 0, None, false);
        for artifact in response.expect("tests").artifacts {
            let file = project.join(&artifact.path_hint);
            let text = fs::read_to_string(&file).unwrap_or_default();
            assert_eq!(text, artifact.content, "{}", file.display());
            files += 1;
        }
    }
    assert_eq!(files, 8);
}
