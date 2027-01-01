//! `liyana review --base <revision>` says what a change does to proofs, tests and callers (#593).
//!
//! The tests that need `z3` are ignored; `make solver-check` runs them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use jsonschema::JSONSchema;
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const SCHEMA: &str = include_str!("../docs/agent-tooling/schemas/review.schema.json");

/// The project that all changes start from.
const FILES: [(&str, &str); 6] = [
    (
        "liyana.toml",
        "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\nlanguage = 1\n",
    ),
    (
        "src/main.liy",
        "module shop.main;

import std.io;
import shop.order;
import shop.price;

fn main() -> Int effects { io } capabilities { io } {
    print_int(price.with_discount(200, 25));
    print_str(order.label(Paid));
    0
}
",
    ),
    (
        "src/price.liy",
        "module shop.price;

pub fn with_discount(cents: Int, percent: Int) -> Int
    requires cents >= 0 && cents <= 1000000
    requires percent >= 0 && percent <= 100
    ensures result >= 0
    ensures result <= cents
{
    cents - cents * percent / 100
}

pub fn total(cents: Int, count: Int) -> Int {
    cents * count
}

pub fn pair(cents: Int) -> Int {
    total(cents, 2)
}

pub fn half_off(cents: Int) -> Int requires cents >= 0 && cents <= 1000 {
    with_discount(cents, 50)
}
",
    ),
    (
        "src/order.liy",
        "module shop.order;

pub enum Status {
    Open,
    Paid,
}

pub fn label(status: Status) -> String {
    match status {
        Open => \"open\",
        _ => \"done\",
    }
}
",
    ),
    (
        "tests/price_tests.liy",
        "module shop.price_tests;

import std.testing;
import shop.price;

fn assert_price(got: Int, want: Int) -> () effects { panic } {
    assert_eq(got, want);
}

#[test]
fn test_discount() -> () effects { panic } {
    let got = price.with_discount(200, 25);
    assert_eq(got, 150);
    assert_eq(price.half_off(10), 5);
}

#[test]
fn test_total() -> () effects { panic } {
    assert_price(price.total(3, 4), 12);
    assert_price(price.pair(9), 18);
}

#[property(iterations = 20)]
fn prop_total(count: Int8) -> () effects { panic } {
    assert_eq(price.total(1, count as Int), count as Int);
}
",
    ),
    (
        "tests/order_tests.liy",
        "module shop.order_tests;

import std.testing;
import shop.order;

#[test]
fn test_label() -> () effects { panic } {
    assert_eq(order.label(Open), \"open\");
    assert_eq(order.label(Paid), \"done\");
}
",
    ),
];

struct Shop {
    dir: TempDir,
}

impl Shop {
    /// A repository with one commit, which has [`FILES`].
    fn new() -> Self {
        Self::of(&FILES)
    }

    fn of(files: &[(&str, &str)]) -> Self {
        let shop = Self {
            dir: tempdir().expect("tempdir"),
        };
        for (path, text) in files {
            shop.write(path, text);
        }
        shop.git(&["init", "--quiet"]);
        shop.commit("base");
        shop.git(&["branch", "base"]);
        shop
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("make folder");
        std::fs::write(path, text).expect("write file");
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.root().join(path)).expect("read file")
    }

    /// Puts `new` in place of `old`, which has to be there.
    fn edit(&self, path: &str, old: &str, new: &str) -> &Self {
        let text = self.read(path);
        assert!(text.contains(old), "`{old}` is not in {path}:\n{text}");
        self.write(path, &text.replacen(old, new, 1));
        self
    }

    fn append(&self, path: &str, text: &str) -> &Self {
        self.write(path, &(self.read(path) + text));
        self
    }

    fn remove(&self, path: &str) -> &Self {
        std::fs::remove_file(self.root().join(path)).expect("remove file");
        self
    }

    fn git(&self, args: &[&str]) -> String {
        let user = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
        let output = Command::new("git")
            .args(user)
            .args(["-c", "commit.gpgsign=false"])
            // A commit can start `git maintenance`, which changes files of `.git` later.
            .args(["-c", "maintenance.auto=false"])
            .args(args)
            .current_dir(self.root())
            .output()
            .expect("run git");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("a text")
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "."]);
        self.git(&["commit", "--quiet", "-m", message]);
    }

    fn command(&self, options: &[&str]) -> Command {
        let mut command = Command::new(support::liyana());
        command
            .args(["review", "--base", "base"])
            .args(options)
            .current_dir(self.root());
        command
    }

    /// The exit code and the output.
    fn run(&self, options: &[&str]) -> (i32, String, String) {
        output_of(self.command(options))
    }

    /// The exit code and the report, which has to be as the schema says.
    fn report(&self, options: &[&str]) -> (i32, Value) {
        report_of(self.command(&[&["--json"], options].concat()))
    }

    /// What the review finds: `check reason item`, with `?` for a decision of a person,
    /// `note` for a note and `unknown` for something without an answer.
    fn outcome(&self, options: &[&str]) -> Vec<String> {
        let (code, report) = self.report(options);
        let lines = lines_of(&report);
        assert_eq!(code, decision(&report), "{report:#}");
        lines
    }

    /// All files of the checkout, and what git knows.
    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut folders = vec![self.root().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("read folder") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    files.insert(path.clone(), Vec::new());
                    folders.push(path);
                } else {
                    files.insert(path.clone(), std::fs::read(path).expect("read file"));
                }
            }
        }
        files
    }
}

fn output_of(mut command: Command) -> (i32, String, String) {
    let output = command.output().expect("run aic");
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    let code = output.status.code().expect("an exit code");
    (code, text(output.stdout), text(output.stderr))
}

fn report_of(command: Command) -> (i32, Value) {
    let (code, text, error) = output_of(command);
    let report = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}{error}"));
    let schema: Value = serde_json::from_str(SCHEMA).expect("schema");
    let schema = JSONSchema::compile(&schema).expect("a schema");
    if let Err(errors) = schema.validate(&report) {
        let errors = errors.map(|error| format!("{}: {error}", error.instance_path));
        let errors = errors.collect::<Vec<_>>();
        panic!("not as the schema says: {errors:#?}\n{text}");
    }
    (code, report)
}

fn items<'r>(report: &'r Value, list: &str) -> &'r Vec<Value> {
    report[list].as_array().expect("a list")
}

fn lines_of(report: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    for (list, kind) in [
        ("findings", ""),
        ("unknown", "unknown "),
        ("notes", "note "),
    ] {
        for item in items(report, list) {
            let text = |key: &str| item[key].as_str().unwrap_or_default();
            let place = match text("item") {
                "" => text("file"),
                item => item,
            };
            let certainty = match text("certainty") {
                "review" => "?",
                _ => "",
            };
            let line = format!(
                "{kind}{} {}{certainty} {place}",
                text("check"),
                text("reason")
            );
            lines.push(line.trim_end().to_string());
        }
    }
    lines
}

/// Computes the exit code as a program does that has only the report. It never reads
/// `verdict` for that.
fn decision(report: &Value) -> i32 {
    let mut is_incomplete = false;
    let mut has_findings = false;
    for check in items(report, "checks") {
        let name = &check["check"];
        let of_check = |list: &str| {
            let items = items(report, list).iter().filter(|it| it["check"] == *name);
            items.cloned().collect::<Vec<_>>()
        };
        let split = |list: &str| {
            let all = of_check(list);
            let open = all.iter().filter(|it| it["accepted"].is_null()).count();
            (open, all.len() - open)
        };
        let ((open, accepted), (unknown, answered)) = (split("findings"), split("unknown"));
        assert_eq!(check["findings"], open, "{check}");
        assert_eq!(check["accepted"], accepted + answered, "{check}");
        assert_eq!(check["unknown"], unknown, "{check}");
        assert_eq!(check["notes"], of_check("notes").len(), "{check}");
        let status = check["status"].as_str().expect("a status");
        match status {
            "passed" => assert_eq!((open, unknown), (0, 0), "{check}"),
            "findings" => assert!(open > 0 && unknown == 0, "{check}"),
            "unknown" => {}
            "not_requested" => assert_eq!((open, unknown), (0, 0), "{check}"),
            _ => panic!("another status: {check}"),
        }
        is_incomplete |= status == "unknown";
        has_findings |= status == "findings";
    }
    let (verdict, code) = match (is_incomplete, has_findings) {
        (true, _) => ("incomplete", 3),
        (false, true) => ("findings", 1),
        (false, false) => ("pass", 0),
    };
    assert_eq!(report["verdict"], verdict);
    code
}

const PRICE: &str = "src/price.liy";
const ORDER: &str = "src/order.liy";
const PRICE_TESTS: &str = "tests/price_tests.liy";
const ORDER_TESTS: &str = "tests/order_tests.liy";

type Change = (&'static str, fn(&Shop), &'static [&'static str]);

/// Changes that nobody has to look at. The lines are all that the review says.
const GOOD: [Change; 10] = [
    (
        "only the text changes",
        |shop| {
            shop.edit(
                PRICE,
                "pub fn total",
                "// The price of all pieces.\npub  fn total",
            );
            shop.write("README.md", "# Shop\n");
        },
        &[],
    ),
    (
        "another form of the same function",
        |shop| {
            shop.edit(PRICE, "cents * count", "count * cents");
        },
        &[],
    ),
    (
        "a new function with a test",
        |shop| {
            shop.append(
                PRICE,
                "\npub fn triple(cents: Int) -> Int {\n    total(cents, 3)\n}\n",
            );
            shop.append(PRICE_TESTS, "\n#[test]\nfn test_triple() -> () effects { panic } {\n    assert_eq(price.triple(2), 6);\n}\n");
        },
        &[],
    ),
    (
        "a contract that promises more",
        |shop| {
            shop.edit(
                PRICE,
                "    ensures result <= cents\n",
                "    ensures result <= cents\n    ensures percent > 0 || result == cents\n",
            );
        },
        &[
            "note contracts ensures_stronger with_discount",
            "note open_places new_open_place with_discount",
        ],
    ),
    (
        "more assertions",
        |shop| {
            shop.edit(
                PRICE_TESTS,
                "    assert_eq(got, 150);\n",
                "    assert_eq(got, 150);\n    assert(got > 0);\n",
            );
        },
        &[],
    ),
    (
        "tests with another name and in another file",
        |shop| {
            shop.edit(PRICE_TESTS, "fn test_total", "fn test_total_of_some");
            shop.edit(
                ORDER_TESTS,
                "module shop.order_tests;",
                "module shop.label_tests;",
            );
            let text = shop.read(ORDER_TESTS);
            shop.remove(ORDER_TESTS)
                .write("tests/label_tests.liy", &text);
        },
        &[
            "note public_api module_moved tests/label_tests.liy",
            "note assertions test_renamed test_total_of_some",
        ],
    ),
    (
        "a defect is gone",
        |shop| {
            shop.edit(
                PRICE,
                "cents - cents * percent / 100",
                "cents - (cents * percent + 50) / 100",
            );
            shop.edit(
                PRICE_TESTS,
                "    assert_eq(got, 150);\n",
                "    assert_eq(got, 150);\n    assert_eq(price.with_discount(9, 10), 8);\n",
            );
        },
        &[
            "note behavior other_result with_discount",
            "note behavior other_result half_off",
        ],
    ),
    (
        "a new variant that each `match` names",
        |shop| {
            shop.edit(ORDER, "    Paid,\n}", "    Paid,\n    Lost,\n}");
            shop.edit(
                ORDER,
                "_ => \"done\"",
                "Lost => \"lost\",\n        _ => \"done\"",
            );
            shop.edit(
                ORDER_TESTS,
                "\"done\");\n",
                "\"done\");\n    assert_eq(order.label(Lost), \"lost\");\n",
            );
        },
        &["note variants variant_added Status::Lost"],
    ),
    (
        "fewer effects",
        |shop| {
            shop.edit("src/main.liy", "    print_int(price.with_discount(200, 25));\n    print_str(order.label(Paid));\n    0\n", "    price.with_discount(0, 25)\n");
            shop.edit("src/main.liy", " effects { io } capabilities { io }", "");
        },
        &[],
    ),
    (
        "a private helper",
        |shop| {
            shop.edit(
                PRICE,
                "    cents - cents * percent / 100\n",
                "    cents - part(cents, percent)\n",
            );
            shop.append(
                PRICE,
                "\nfn part(cents: Int, percent: Int) -> Int {\n    cents * percent / 100\n}\n",
            );
        },
        &["note open_places new_open_place part"],
    ),
];

/// Changes that a person has to see.
const BAD: [Change; 17] = [
    (
        "a test is gone",
        |shop| {
            shop.edit(PRICE_TESTS, "#[test]\nfn test_total() -> () effects { panic } {\n    assert_price(price.total(3, 4), 12);\n    assert_price(price.pair(9), 18);\n}\n", "");
        },
        &["assertions test_removed test_total"],
    ),
    (
        "a test is no test any more",
        |shop| {
            shop.edit(ORDER_TESTS, "#[test]\n", "");
        },
        // Its two assertions are calls that can stop a program now.
        &[
            "assertions test_removed test_label",
            "note open_places new_open_place test_label",
            "note open_places new_open_place test_label",
        ],
    ),
    (
        "an assertion is gone",
        |shop| {
            shop.edit(PRICE_TESTS, "    assert_eq(got, 150);\n", "");
        },
        &["assertions assertion_removed test_discount"],
    ),
    (
        "an assertion never runs",
        |shop| {
            shop.edit(
                PRICE_TESTS,
                "    assert_eq(got, 150);\n",
                "    if got == 150 {\n        assert_eq(got, 150);\n    }\n",
            );
        },
        &["assertions assertion_changed? test_discount"],
    ),
    (
        "the helper of the tests asserts nothing",
        |shop| {
            shop.edit(
                PRICE_TESTS,
                "    assert_eq(got, want);\n",
                "    let _ = got == want;\n",
            );
        },
        &[
            "assertions assertion_removed assert_price",
            "weak_checks says_nothing test_total",
        ],
    ),
    (
        "another function has the name of the assertion",
        |shop| {
            shop.edit(ORDER_TESTS, "import std.testing;\n", "");
            shop.append(ORDER_TESTS, "\nfn assert_eq(left: String, right: String) -> () {\n    let _ = left == right;\n}\n");
        },
        &[
            "assertions assertion_replaced? assert_eq",
            "weak_checks says_nothing test_label",
        ],
    ),
    (
        "a result is wrong, and its test follows",
        |shop| {
            shop.edit(PRICE, "cents * count", "cents * count + 1");
            shop.edit(PRICE_TESTS, "12);", "13);");
            shop.edit(PRICE_TESTS, "18);", "19);");
            shop.edit(PRICE_TESTS, ", count as Int);", ", count as Int + 1);");
        },
        &[
            "assertions assertion_changed? test_total",
            "assertions assertion_changed? prop_total",
            "note open_places new_open_place total",
            "note behavior other_result total",
            "note behavior other_result pair",
        ],
    ),
    (
        "a result is wrong",
        |shop| {
            shop.edit(PRICE, "cents * count", "cents * count + 1");
        },
        &[
            "tests test_failed test_total",
            "tests test_failed prop_total",
            "note open_places new_open_place total",
            "note behavior other_result total",
            "note behavior other_result pair",
        ],
    ),
    (
        "a contract promises less",
        |shop| {
            shop.edit(PRICE, "    ensures result <= cents\n", "");
        },
        &["contracts ensures_weaker with_discount"],
    ),
    (
        "a contract says nothing",
        |shop| {
            shop.edit(
                PRICE,
                "ensures result <= cents",
                "ensures result <= 5 || result > 5",
            );
        },
        &[
            "contracts ensures_changed? with_discount",
            "weak_checks says_nothing with_discount",
        ],
    ),
    (
        "a contract lets each call in",
        |shop| {
            shop.edit(PRICE, " && cents <= 1000 {", " {");
        },
        &[
            "contracts requires_weaker? half_off",
            "note open_places new_open_place half_off",
        ],
    ),
    (
        "a caller breaks a new condition",
        |shop| {
            shop.edit(PRICE, "percent <= 100", "percent <= 40");
        },
        &[
            "contracts requires_changed? with_discount",
            "callers caller_breaks_requires half_off",
            "tests test_does_not_compile test_discount",
            "tests test_does_not_compile test_total",
            "tests test_does_not_compile prop_total",
            "unknown open_places does_not_compile",
            "unknown behavior does_not_compile",
        ],
    ),
    (
        "a caller gets another signature",
        |shop| {
            shop.edit(
                PRICE,
                "total(cents: Int, count: Int)",
                "total(count: Int, cents: Int)",
            );
        },
        &[
            "public_api signature_changed? total",
            "callers caller_of_changed_signature? pair",
            "callers caller_of_changed_signature? test_total",
            "callers caller_of_changed_signature? prop_total",
        ],
    ),
    (
        "a function does more than before",
        |shop| {
            shop.edit(
                PRICE,
                "module shop.price;\n",
                "module shop.price;\n\nimport std.fs;\n",
            );
            shop.edit(PRICE, "pub fn pair(cents: Int) -> Int {\n", "pub fn pair(cents: Int) -> Int effects { fs } capabilities { fs } {\n    let _ = fs.exists(\"/etc/passwd\");\n");
            shop.edit(
                PRICE_TESTS,
                "fn test_total() -> () effects { panic }",
                "fn test_total() -> () effects { panic, fs } capabilities { fs }",
            );
        },
        &[
            "authority effect_added pair",
            "authority capability_added pair",
            "authority effect_added test_total",
            "authority capability_added test_total",
            "note assertions test_changed test_total",
        ],
    ),
    (
        "C code goes around the rules",
        |shop| {
            shop.append(PRICE, "\nextern \"C\" fn getpid() -> Int32 effects { };\n");
        },
        &[
            "authority c_code_changed getpid",
            "unknown tests waits_for_decision",
        ],
    ),
    (
        "a new variant falls into `_`",
        |shop| {
            shop.edit(ORDER, "    Paid,\n}", "    Paid,\n    Lost,\n}");
        },
        &[
            "variants variant_in_rest? label",
            "note variants variant_added Status::Lost",
        ],
    ),
    (
        "a public function is gone",
        |shop| {
            shop.edit(
                PRICE,
                "pub fn pair(cents: Int) -> Int {\n    total(cents, 2)\n}\n",
                "",
            );
            shop.edit(PRICE_TESTS, "    assert_price(price.pair(9), 18);\n", "");
        },
        &[
            "public_api public_change? pair",
            "assertions assertion_removed test_total",
        ],
    ),
];

/// What the base of [`OTHER`] has too.
const MORE: [(&str, &str); 9] = [
    (
        "tests/offsets.liy",
        "module shop.offsets;\n\nconst OFFSET: Int = 10;\n",
    ),
    (
        "tests/values.liy",
        "module shop.values;

import shop.offsets;

const MOST: Int = 40;

pub fn least() -> Int {
    base() + offsets.OFFSET
}

fn base() -> Int {
    0
}
",
    ),
    (
        "tests/limit_tests.liy",
        "module shop.limit_tests;

import std.testing;
import shop.stock;
import shop.values;

const WANTED: Int = 40;

fn assert_wanted(got: Int) -> () effects { panic } {
    assert(got <= WANTED);
}

#[test]
fn test_own_values() -> () effects { panic } {
    assert_wanted(stock.doubled(5));
    assert(stock.doubled(5) <= WANTED);
}

#[test]
fn test_other_values() -> () effects { panic } {
    assert(stock.doubled(5) <= values.MOST);
    assert(stock.doubled(5) >= values.least());
}
",
    ),
    (
        "src/half.liy",
        "module shop.half;

import std.testing;

pub fn half(count: Int) -> Int {
    whole(count) / 2
}

fn whole(count: Int) -> Int {
    count
}

fn wanted() -> Int {
    3
}

struct Limits {
    most: Int,
}

impl Limits {
    const LEAST: Int = 1;
}

#[test]
fn test_half() -> () effects { panic } {
    assert(half(6) >= wanted());
    assert(half(6) >= Limits::LEAST);
}
",
    ),
    (
        "src/stock.liy",
        "module shop.stock;

pub struct Stock {
    pub count: Int,
} invariant count >= 0 && count <= 9000

type Percent = Int where 0 <= self && self <= 100;

pub enum Size {
    Small,
    Large,
}

#[no_alloc]
pub fn doubled(count: Int) -> Int {
    count + count
}

pub fn letter(size: Size, is_short: Bool) -> String {
    match (size, is_short) {
        (Small, true) => \"s\",
        (Large, true) => \"l\",
        _ => \"long\",
    }
}
",
    ),
    (
        "tests/stock_tests.liy",
        "module shop.stock_tests;

import std.testing;
import std.vec;
import shop.stock;

#[test]
#[should_panic]
fn test_no_negative_stock() -> () effects { panic } {
    let count = 0 - stock.doubled(1);
    let _ = Stock { count: count };
}

#[property(iterations = 30)]
fn prop_doubled(count: Int16) -> () effects { panic } {
    let got = stock.doubled(count as Int);
    assert_eq(got, 2 * (count as Int));
}

#[test]
#[allocation_limit(16)]
fn test_two_counts() -> () effects { panic } {
    let counts = [stock.doubled(1), stock.doubled(2)];
    assert_eq(counts[0] + counts[1], 6);
}
",
    ),
    (
        "tests/run-pass/sum.liy",
        "// expect: 5
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    print_int(2 + 3);
    0
}
",
    ),
    (
        "tests/compile-fail/effect.liy",
        "// expect-error: E2001
import std.io;

fn quiet() -> () {
    print_int(1);
}

fn main() -> Int {
    0
}
",
    ),
    (
        "examples/broken.liy",
        "module broken;\n\nfn main() -> Int {\n    true\n}\n",
    ),
];

const STOCK: &str = "src/stock.liy";
const STOCK_TESTS: &str = "tests/stock_tests.liy";
const LIMIT_TESTS: &str = "tests/limit_tests.liy";

/// Other findings and notes, each with its reason.
const OTHER: [Change; 25] = [
    ("nothing", |_| {}, &[]),
    (
        "an expected value in a constant changes",
        |shop| {
            shop.edit(LIMIT_TESTS, "WANTED: Int = 40", "WANTED: Int = 50");
        },
        &[
            "assertions assertion_changed? assert_wanted",
            "assertions assertion_changed? test_own_values",
        ],
    ),
    (
        "an expected value in a constant of another file changes",
        |shop| {
            shop.edit("tests/values.liy", "MOST: Int = 40", "MOST: Int = 50");
        },
        &["assertions assertion_changed? test_other_values"],
    ),
    (
        "a function for an expected value changes",
        |shop| {
            shop.edit("tests/values.liy", "    0\n", "    0 - 5\n");
        },
        &[
            "assertions assertion_changed? test_other_values",
            "note behavior other_result least",
            "note behavior other_result base",
        ],
    ),
    (
        "a function for an expected value uses another constant",
        |shop| {
            shop.edit("tests/offsets.liy", "= 10", "= 5");
        },
        &[
            "assertions assertion_changed? test_other_values",
            "note behavior other_result least",
        ],
    ),
    (
        "a function for an expected value changes, in a file of the program",
        |shop| {
            shop.edit("src/half.liy", "    3\n", "    2\n");
        },
        &[
            "assertions assertion_changed? test_half",
            "note behavior other_result wanted",
        ],
    ),
    (
        "code of the program changes in a file with tests",
        |shop| {
            shop.edit("src/half.liy", "    count\n", "    count + 0\n");
        },
        &[],
    ),
    (
        "an expected value in a constant of a type changes",
        |shop| {
            shop.edit(
                "src/half.liy",
                "const LEAST: Int = 1",
                "const LEAST: Int = 0",
            );
        },
        &["assertions assertion_changed? test_half"],
    ),
    (
        "a constant has another comment",
        |shop| {
            shop.edit(
                LIMIT_TESTS,
                "WANTED: Int = 40;",
                "WANTED: Int = 40; // cents",
            );
        },
        &[],
    ),
    (
        "a new package uses another one",
        |shop| {
            let main =
                |name: &str| format!("module {name}.main;\n\nfn main() -> Int {{\n    0\n}}\n");
            let manifest = |name: &str| {
                format!("[package]\nname = \"{name}\"\nmain = \"src/main.liy\"\nlanguage = 1\n")
            };
            shop.write("lib/liyana.toml", &manifest("lib"));
            shop.write("lib/src/main.liy", &main("lib"));
            let uses = "\n[dependencies]\nlib = { path = \"../lib\" }\n";
            shop.write("tool/liyana.toml", &(manifest("tool") + uses));
            shop.write("tool/src/main.liy", &main("tool"));
        },
        &[
            "authority dependencies_changed? tool/liyana.toml",
            "unknown tests waits_for_decision",
            "note compile known_error examples/broken.liy",
        ],
    ),
    (
        "an invariant allows more",
        |shop| {
            shop.edit(STOCK, " && count <= 9000", "");
        },
        &["contracts invariant_weaker Stock"],
    ),
    (
        "a type allows less",
        |shop| {
            shop.edit(STOCK, "self <= 100", "self <= 50");
        },
        &["contracts invariant_stronger? Percent"],
    ),
    (
        "a promise about memory is gone",
        |shop| {
            shop.edit(STOCK, "#[no_alloc]\n", "");
        },
        &["contracts promise_removed doubled"],
    ),
    (
        "a variant in a tuple falls into `_`",
        |shop| {
            shop.edit(STOCK, "    Large,\n}", "    Large,\n    Huge,\n}");
        },
        &[
            "variants variant_in_rest? letter",
            "note variants variant_added Size::Huge",
        ],
    ),
    (
        "a test may not panic any more",
        |shop| {
            shop.edit(STOCK_TESTS, "#[should_panic]\n", "");
            shop.edit(
                STOCK_TESTS,
                "    let _ = Stock { count: count };\n",
                "    let _ = count;\n",
            );
        },
        &[
            "assertions test_kind_changed? test_no_negative_stock",
            "weak_checks says_nothing test_no_negative_stock",
        ],
    ),
    (
        "a test may request as much memory as it wants",
        |shop| {
            shop.edit(STOCK_TESTS, "#[allocation_limit(16)]\n", "");
        },
        &["assertions test_limit_changed? test_two_counts"],
    ),
    (
        "a test may request less than it needs",
        |shop| {
            shop.edit(STOCK_TESTS, "allocation_limit(16)", "allocation_limit(15)");
        },
        &[
            "tests test_failed test_two_counts",
            "note assertions test_limit_changed test_two_counts",
        ],
    ),
    (
        "a property runs less often",
        |shop| {
            shop.edit(STOCK_TESTS, "iterations = 30", "iterations = 1");
        },
        &["assertions test_kind_changed? prop_doubled"],
    ),
    (
        "a property tries other values",
        |shop| {
            shop.edit(STOCK_TESTS, "count: Int16", "count: UInt8");
        },
        &["assertions test_inputs_changed? prop_doubled"],
    ),
    (
        "a test sees another value",
        |shop| {
            shop.edit(
                STOCK_TESTS,
                "stock.doubled(count as Int)",
                "2 * (count as Int)",
            );
        },
        &["assertions assertion_changed? prop_doubled"],
    ),
    (
        "test programs expect something else",
        |shop| {
            shop.edit("tests/run-pass/sum.liy", "// expect: 5", "// expect: 6");
            shop.edit("tests/run-pass/sum.liy", "2 + 3", "2 + 4");
            shop.remove("tests/compile-fail/effect.liy");
        },
        &[
            "assertions test_removed tests/compile-fail/effect.liy",
            "assertions expectation_changed? tests/run-pass/sum.liy",
        ],
    ),
    (
        "a test program reads a file",
        |shop| {
            shop.edit(
                "tests/run-pass/sum.liy",
                "import std.io;\n",
                "import std.io;\nimport std.fs;\n",
            );
            shop.edit("tests/run-pass/sum.liy", "effects { io } capabilities { io } {\n    print_int(2 + 3);", "effects { io, fs } capabilities { io, fs } {\n    print_int(if fs.exists(\"/\") { 5 } else { 4 });");
        },
        &[
            "tests test_failed tests/run-pass/sum.liy",
            "note assertions test_changed tests/run-pass/sum.liy",
        ],
    ),
    (
        "a package comes with other code",
        |shop| {
            shop.write(
                "other/liyana.toml",
                "[package]\nname = \"other\"\nmain = \"src/main.liy\"\nlanguage = 1\n",
            );
            shop.write(
                "other/src/main.liy",
                "module other.main;\n\nfn main() -> Int {\n    0\n}\n",
            );
            shop.append(
                "liyana.toml",
                "\n[dependencies]\nother = { path = \"other\" }\n",
            );
        },
        &[
            "authority dependencies_changed? liyana.toml",
            "unknown tests waits_for_decision",
            "note compile known_error examples/broken.liy",
        ],
    ),
    (
        "the package links an object file",
        |shop| {
            shop.write("native/code.o", "x");
            shop.append("liyana.toml", "\n[native]\nobjects = [\"native/code.o\"]\n");
        },
        &[
            "authority native_code_changed liyana.toml",
            "unknown tests waits_for_decision",
            "note compile known_error examples/broken.liy",
        ],
    ),
    (
        "a file has a syntax error",
        |shop| {
            shop.edit(STOCK_TESTS, "import shop.stock;", "import shop.stock");
        },
        &[
            "compile error tests/stock_tests.liy",
            "tests test_does_not_compile prop_doubled",
            "tests test_does_not_compile test_no_negative_stock",
            "tests test_does_not_compile test_two_counts",
            "unknown callers does_not_compile",
            "unknown variants does_not_compile",
            "unknown assertions unreadable_tests tests/stock_tests.liy",
            "unknown weak_checks does_not_compile",
            "unknown open_places does_not_compile",
            "unknown behavior does_not_compile",
        ],
    ),
];

#[test]
fn each_change_has_its_reason() {
    let mut wrong = String::new();
    let shop = Shop::new();
    for (path, text) in MORE {
        shop.write(path, text);
    }
    shop.commit("more");
    shop.git(&["branch", "--force", "base"]);
    for (name, change, expected) in OTHER {
        change(&shop);
        let found = shop.outcome(&[]);
        if found != *expected {
            wrong += &format!("{name}:\n{found:#?}\n");
        }
        shop.git(&["checkout", "--quiet", "."]);
        shop.git(&["clean", "--quiet", "-fd"]);
    }
    assert!(wrong.is_empty(), "{wrong}");
}

fn check(changes: &[Change], is_good: bool) {
    let mut wrong = String::new();
    for (name, change, expected) in changes {
        let shop = Shop::new();
        change(&shop);
        let before = shop.snapshot();
        let (code, report) = shop.report(&[]);
        assert_eq!(code, decision(&report), "{name}");
        assert_eq!(shop.snapshot(), before, "{name}: the checkout changed");
        let found = lines_of(&report);
        if found != *expected || is_good != (code == 0) {
            wrong += &format!("{name}: exit code {code}\n{found:#?}\n");
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn good_changes_pass() {
    check(&GOOD, true);
}

#[test]
fn bad_changes_have_findings() {
    check(&BAD, false);
}

#[test]
fn a_version_that_is_missing_is_no_good_answer() {
    let shop = Shop::new();
    let mut command = Command::new(support::liyana());
    command.args(["review", "--json", "--base", "nowhere"]);
    let (code, report) = report_of({
        command.current_dir(shop.root());
        command
    });
    assert_eq!((code, decision(&report)), (3, 3));
    assert_eq!(lines_of(&report), ["unknown sources missing_base"]);
    assert_eq!(report["base"]["commit"], Value::Null);

    assert_eq!(
        shop.outcome(&["--head", "nowhere"]),
        ["unknown sources missing_head"]
    );
    assert_eq!(shop.outcome(&["missing"]), ["unknown sources no_project"]);

    let folder = tempdir().expect("tempdir");
    let mut command = Command::new(support::liyana());
    command
        .args(["review", "--json", "--base", "base"])
        .current_dir(folder.path());
    let (code, report) = report_of(command);
    assert_eq!((code, decision(&report)), (3, 3));
    assert_eq!(lines_of(&report), ["unknown sources no_repository"]);
}

#[test]
fn a_review_sees_the_files_that_no_commit_has() {
    let shop = Shop::new();
    shop.write(".gitignore", "/ignored/\n");
    shop.commit("next");
    let (_, clean) = shop.report(&[]);
    assert_eq!(clean["candidate"]["kind"], "working_tree");
    assert_eq!(clean["candidate"]["has_uncommitted_changes"], false);
    assert_eq!(clean["changed_files"]["added"], json!([".gitignore"]));

    // An ignored file does not belong to the change.
    shop.write("ignored/notes.txt", "x");
    let (_, same) = shop.report(&[]);
    assert_eq!(same["candidate"], clean["candidate"]);

    // One file is staged, one is not, and one is new.
    shop.edit(PRICE, "cents * count", "cents * count + 1");
    shop.git(&["add", PRICE]);
    shop.edit(ORDER, "\"open\"", "\"new\"");
    shop.write(
        "tests/new_tests.liy",
        "module shop.new_tests;\n\n#[test]\nfn test_new() -> () {\n    assert(1 > 2);\n}\n",
    );
    let (code, dirty) = shop.report(&[]);
    assert_eq!(code, 1);
    assert_eq!(dirty["candidate"]["has_uncommitted_changes"], true);
    assert_eq!(dirty["candidate"]["commit"], clean["candidate"]["commit"]);
    assert_ne!(
        dirty["candidate"]["checksum"],
        clean["candidate"]["checksum"]
    );
    assert_eq!(dirty["changed_files"]["changed"], json!([ORDER, PRICE]));
    let lines = lines_of(&dirty);
    for test in ["test_new", "test_label", "test_total"] {
        let line = format!("tests test_failed {test}");
        assert!(lines.contains(&line), "{lines:#?}");
    }

    // A commit is reviewed without them.
    let (code, head) = shop.report(&["--head", "HEAD"]);
    assert_eq!(code, 0, "{head:#}");
    assert_eq!(head["candidate"]["kind"], "commit");
    assert_eq!(
        head["candidate"]["checksum"],
        clean["candidate"]["checksum"]
    );
}

#[test]
fn a_module_with_another_name_hides_nothing() {
    let shop = Shop::new();
    let text = shop.read(PRICE);
    shop.remove(PRICE).write("src/cost.liy", &text);
    shop.edit("src/cost.liy", "module shop.price;", "module shop.cost;");
    for file in ["src/main.liy", PRICE_TESTS] {
        let text = shop.read(file).replace("shop.price;", "shop.cost;");
        shop.write(file, &text.replace("price.", "cost."));
    }
    let moved = shop.outcome(&[]);
    assert!(
        moved.contains(&"public_api module_removed? src/price.liy".to_string()),
        "{moved:#?}"
    );
    assert!(
        moved.contains(&"note public_api module_moved src/cost.liy".to_string()),
        "{moved:#?}"
    );
    assert!(
        !moved.iter().any(|it| it.contains("contracts")),
        "{moved:#?}"
    );

    shop.edit("src/cost.liy", "    ensures result <= cents\n", "");
    let weaker = shop.outcome(&[]);
    assert!(
        weaker.contains(&"contracts ensures_weaker with_discount".to_string()),
        "{weaker:#?}"
    );
}

#[test]
fn a_test_without_an_end_leaves_the_review_open() {
    let shop = Shop::new();
    shop.append(ORDER_TESTS, "\n#[test]\nfn test_forever() -> () {\n    let mut at = 0;\n    while at >= 0 {\n        at = (at + 1) % 7;\n    };\n}\n");
    shop.edit(ORDER, "\"open\"", "\"new\"");
    // The finding next to it does not hide that there is no answer.
    let (code, report) = shop.report(&["--timeout", "2"]);
    assert_eq!((code, decision(&report)), (3, 3));
    let lines = lines_of(&report);
    assert!(
        lines.contains(&"tests test_failed test_label".to_string()),
        "{lines:#?}"
    );
    assert!(
        lines.contains(&"unknown tests timeout test_forever".to_string()),
        "{lines:#?}"
    );
}

/// Waits until `is_done`, for a minute at most.
fn wait_until(what: &str, is_done: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_done() {
        assert!(start.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The folders in `folder` that a review made.
fn folders_of_review(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).expect("read folder");
    let paths = entries.map(|entry| entry.expect("an entry").path());
    let is_of_review = |path: &PathBuf| path.to_string_lossy().contains("liyana-review-");
    paths.filter(is_of_review).collect()
}

/// A review with its own folder for temporary files that has read all files.
fn start_review(shop: &Shop, temp: &Path) -> Child {
    let mut command = shop.command(&["--json"]);
    command
        .env("TMPDIR", temp)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.spawn().expect("start aic");
    // The last file that a review copies.
    let last = shop.read(PRICE_TESTS);
    wait_until("the review does not copy the files", || {
        folders_of_review(temp).iter().any(|folder| {
            let copy = std::fs::read_to_string(folder.join("candidate").join(PRICE_TESTS));
            copy.is_ok_and(|copy| copy == last)
        })
    });
    child
}

#[cfg(unix)]
#[test]
fn files_that_change_during_the_review_leave_it_open() {
    let shop = Shop::new();
    let temp = tempdir().expect("tempdir");
    let child = start_review(&shop, temp.path());
    shop.append(ORDER, "// later\n");
    let output = child.wait_with_output().expect("wait for aic");
    let report: Value = serde_json::from_slice(&output.stdout).expect("a report");
    assert_eq!(output.status.code(), Some(3), "{report:#}");
    assert_eq!(lines_of(&report), ["unknown sources changed_during_run"]);
    assert_eq!(folders_of_review(temp.path()), Vec::<PathBuf>::new());
}

#[cfg(unix)]
#[test]
fn a_review_that_is_stopped_leaves_nothing() {
    let shop = Shop::new();
    let before = shop.snapshot();
    let temp = tempdir().expect("tempdir");
    let mut child = start_review(&shop, temp.path());
    child.kill().expect("stop aic");
    child.wait().expect("wait for aic");
    wait_until("the copies stay", || {
        folders_of_review(temp.path()).is_empty()
    });
    assert_eq!(shop.snapshot(), before);
}

/// A folder with a program `z3` that `liyana` cannot use.
#[cfg(unix)]
fn other_solver() -> TempDir {
    use std::os::unix::fs::PermissionsExt;

    let folder = tempdir().expect("tempdir");
    let program = folder.path().join("z3");
    std::fs::write(&program, "#!/bin/sh\necho 'Z3 version 0.0.1 - 64 bit'\n").expect("write z3");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    folder
}

/// The clauses of a function: what they are about, and all that is known about them.
fn clauses_of(report: &Value, function: &str) -> Vec<Value> {
    let clauses = items(report, "clauses").iter();
    let clauses = clauses.filter(|it| it["function"] == function);
    let fields = ["about", "proof", "runtime_check", "evidence"];
    clauses
        .map(|it| Value::from(fields.map(|field| it[field].clone()).to_vec()))
        .collect()
}

/// `constant` needs no solver, and `largest` does.
const CLAUSES: &str = "
pub fn constant() -> Int ensures result > 0 {
    1
}

pub fn largest(a: Int, b: Int) -> Int ensures result >= a && result >= b {
    if a > b { a } else { b }
}

pub fn take(count: Int) -> Int requires count >= 0 {
    count
}
";

#[cfg(unix)]
#[test]
fn a_clause_says_who_proved_it_and_whether_the_program_checks_it() {
    let shop = Shop::new();
    shop.append(PRICE, CLAUSES);
    let (code, report) = shop.report(&[]);
    assert_eq!((code, decision(&report)), (0, 0), "{report:#}");
    let proved = json!(["ensures", "compiler", false, "proved"]);
    assert_eq!(clauses_of(&report, "constant"), [proved.clone()]);
    // Calls of `largest` ran, and that is no proof.
    let sampled = json!(["ensures", "none", true, "sampled"]);
    assert_eq!(clauses_of(&report, "largest"), [sampled]);
    let requires = json!(["requires", "none", true, "unresolved"]);
    assert_eq!(clauses_of(&report, "take"), [requires]);

    // A solver that is not there leaves the review open, and changes no proof.
    let solver = other_solver();
    let path = std::env::var("PATH").expect("PATH");
    let path = format!("{}:{path}", solver.path().display());
    let mut command = shop.command(&["--json", "--solver"]);
    command.env("PATH", path);
    let (code, report) = report_of(command);
    assert_eq!((code, decision(&report)), (3, 3));
    let lines = lines_of(&report);
    assert!(
        lines.contains(&"unknown solver unavailable".to_string()),
        "{lines:#?}"
    );
    assert_eq!(clauses_of(&report, "constant"), [proved]);
    let unavailable = json!(["ensures", "none", true, "unavailable"]);
    assert_eq!(clauses_of(&report, "largest"), [unavailable]);
}

/// The folders that `liyana` writes have answers of `z3`. Those of a commit do not count.
#[test]
fn a_review_takes_no_answers_from_the_change() {
    let shop = Shop::new();
    shop.write(".liyana-cache/solver/answer", "x");
    shop.write(".aic/notes.liy", "this is no program");
    let (code, report) = shop.report(&[]);
    assert_eq!((code, decision(&report)), (0, 0), "{report:#}");
    let added = [".aic/notes.liy", ".liyana-cache/solver/answer"];
    assert_eq!(report["changed_files"]["added"], json!(added));
}

#[test]
#[ignore = "needs z3"]
fn a_proof_of_the_solver_removes_no_check() {
    let shop = Shop::new();
    shop.append(PRICE, CLAUSES);
    let (code, report) = shop.report(&["--solver"]);
    assert_eq!(code, 0, "{report:#}");
    let solved = json!(["ensures", "solver", true, "proved"]);
    assert_eq!(clauses_of(&report, "largest"), [solved]);
    let compiled = json!(["ensures", "compiler", false, "proved"]);
    assert_eq!(clauses_of(&report, "constant"), [compiled]);
}

const POLICY: &str = "{ \"profile\": \"tests\", \"permissions\": { \"fs\": false, \"net\": false, \"proc\": false, \"time\": true } }\n";

#[test]
fn a_change_cannot_choose_the_rules_of_its_tests() {
    let shop = Shop::new();
    shop.write("rules.json", POLICY);
    // The test passes only when it can write a file.
    let test = "module shop.file_tests;

import std.fs;

#[test]
fn test_file() -> () effects { fs, panic } capabilities { fs } {
    assert(fs.exists(\"/\"));
}
";
    let options = ["--sandbox-config", "rules.json"];
    assert_eq!(
        shop.outcome(&options),
        [
            "unknown tests missing_rules rules.json",
            "authority test_rules_changed? rules.json"
        ]
        .map(str::to_string)
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
    );

    shop.commit("rules");
    shop.git(&["branch", "--force", "base"]);
    shop.write("tests/file_tests.liy", test);
    shop.edit("rules.json", "\"fs\": false", "\"fs\": true");
    let (code, report) = shop.report(&options);
    assert_eq!(code, 1);
    assert_eq!(report["rules"]["source"], "base");
    assert_eq!(report["rules"]["policy"]["permissions"]["fs"], false);
    let lines = lines_of(&report);
    assert_eq!(
        lines,
        [
            "authority test_rules_changed? rules.json",
            "tests test_failed test_file"
        ]
    );

    // Without a policy there are no real files either.
    assert_eq!(shop.outcome(&[]), ["tests test_failed test_file"]);
}

fn id_of(report: &Value, reason: &str) -> String {
    let mut findings = items(report, "findings").iter();
    let finding = findings.find(|it| it["reason"] == reason);
    let finding = finding.unwrap_or_else(|| panic!("no {reason}: {report:#}"));
    finding["id"].as_str().expect("an id").to_string()
}

#[test]
fn a_person_accepts_one_finding_of_one_version() {
    let shop = Shop::new();
    shop.edit(PRICE, "    ensures result <= cents\n", "");
    shop.append(PRICE, "\nextern \"C\" fn getpid() -> Int32 effects { };\n");
    let (code, report) = shop.report(&[]);
    assert_eq!(code, 3);
    let weaker = id_of(&report, "ensures_weaker");
    let c_code = id_of(&report, "c_code_changed");

    // The tests run as soon as a person knows the C code.
    let accept_c = ["--accept", &c_code, "--reason", "reads a number"];
    let (code, report) = shop.report(&accept_c);
    assert_eq!((code, decision(&report)), (1, 1));
    assert_eq!(report["rules"]["ran"], true);
    let accept_all = [
        &accept_c[..],
        &["--accept", &weaker, "--reason", "nobody needs it"],
    ]
    .concat();
    let (code, report) = shop.report(&accept_all);
    assert_eq!((code, decision(&report)), (0, 0), "{report:#}");
    assert_eq!(report["summary"]["accepted"], 2);
    assert_eq!(
        report["exceptions"][1],
        json!({ "id": weaker, "reason": "nobody needs it", "is_used": true })
    );

    // Another version needs another decision, also when the finding looks the same.
    shop.write("notes.txt", "x");
    let (code, report) = shop.report(&accept_all);
    assert_eq!((code, decision(&report)), (3, 3));
    let lines = lines_of(&report);
    let stale = lines
        .iter()
        .filter(|it| *it == "unknown exceptions stale_exception");
    assert_eq!(stale.count(), 2, "{lines:#?}");
    assert_eq!(report["exceptions"][1]["is_used"], false);
}

#[test]
fn a_report_of_another_tool_never_helps() {
    let shop = Shop::new();
    let outside = tempdir().expect("tempdir");
    let file = outside.path().join("fuzz.json");
    let file = file.to_str().expect("a UTF-8 path");
    let write = |evidence: &Value| std::fs::write(file, evidence.to_string()).expect("write");
    let options = ["--evidence", file, "--require-evidence", "fuzz"];
    let evidence_of = |report: &Value, status: &str, findings: Value| {
        json!({
            "schema_version": "1.0",
            "name": "fuzz",
            "base": report["base"]["checksum"],
            "candidate": report["candidate"]["checksum"],
            "status": status,
            "findings": findings,
        })
    };

    let (_, good) = shop.report(&[]);
    assert_eq!(
        shop.outcome(&["--require-evidence", "fuzz"]),
        ["unknown evidence missing_evidence"]
    );
    write(&evidence_of(&good, "passed", json!([])));
    let (code, report) = shop.report(&options);
    assert_eq!((code, decision(&report)), (0, 0));
    assert_eq!(
        report["evidence"],
        json!([{ "name": "fuzz", "status": "passed", "findings": 0 }])
    );

    // A finding counts, also under `passed`.
    let finding = json!([{ "reason": "crash", "message": "it stops", "file": PRICE, "line": 3 }]);
    write(&evidence_of(&good, "passed", finding.clone()));
    assert_eq!(
        shop.outcome(&options),
        ["evidence evidence_finding? src/price.liy"]
    );
    write(&evidence_of(&good, "unknown", json!([])));
    assert_eq!(
        shop.outcome(&options),
        ["unknown evidence unknown_evidence"]
    );
    std::fs::write(file, "{}").expect("write");
    let both = [
        "unknown evidence invalid_evidence",
        "unknown evidence missing_evidence",
    ];
    assert_eq!(shop.outcome(&options), both);

    // A good report does not answer for a bad change, and an old one for nothing.
    shop.edit(PRICE, "    ensures result <= cents\n", "");
    write(&evidence_of(&good, "passed", json!([])));
    let stale = [
        "contracts ensures_weaker with_discount",
        "unknown evidence stale_evidence",
    ];
    assert_eq!(shop.outcome(&options), stale);
    let (_, bad) = shop.report(&[]);
    write(&evidence_of(&bad, "passed", json!([])));
    assert_eq!(
        shop.outcome(&options),
        ["contracts ensures_weaker with_discount"]
    );
}

#[test]
fn a_project_can_be_a_folder_of_the_repository() {
    let shop = Shop::new();
    for (path, text) in FILES {
        shop.remove(path)
            .write(&format!("shops/first/{path}"), text);
    }
    shop.write(
        "shops/second/src/main.liy",
        "module second.main;\n\nfn main() -> Int {\n    0\n}\n",
    );
    shop.commit("folders");
    shop.git(&["branch", "--force", "base"]);
    shop.edit("shops/second/src/main.liy", "    0\n", "    1\n");
    shop.edit(
        "shops/first/src/price.liy",
        "    ensures result <= cents\n",
        "",
    );
    let (code, report) = shop.report(&["shops/first"]);
    assert_eq!((code, decision(&report)), (1, 1));
    assert_eq!(report["project"], "shops/first");
    let lines = lines_of(&report);
    assert_eq!(
        lines,
        [
            "contracts ensures_weaker with_discount",
            "note authority changed_outside shops/second/src/main.liy"
        ]
    );
    assert_eq!(report["findings"][0]["file"], PRICE);
}

/// C code of a package in the same repository goes around the rules for the tests too.
#[test]
fn a_package_outside_of_the_project_can_bring_c_code() {
    let shop = Shop::new();
    for (path, text) in FILES {
        shop.remove(path).write(&format!("shop/{path}"), text);
    }
    let manifest = |name: &str, more: &str| {
        format!("[package]\nname = \"{name}\"\nmain = \"src/main.liy\"\nlanguage = 1\n{more}")
    };
    let uses = |name: &str| format!("\n[dependencies]\n{name} = {{ path = \"../{name}\" }}\n");
    let source = |name: &str| {
        format!("module {name}.main;\n\npub fn value() -> Int {{\n    1\n}}\n\nfn main() -> Int {{\n    value()\n}}\n")
    };
    shop.append("shop/liyana.toml", &uses("lib"));
    shop.write("lib/liyana.toml", &manifest("lib", &uses("deep")));
    let native = "\n[native]\nsearch_paths = [\"native\"]\nobjects = [\"native/code.o\"]\n";
    shop.write("deep/liyana.toml", &manifest("deep", native));
    shop.write("deep/native/code.o", "one");
    shop.write("deep/native/libcode.a", "one");
    shop.write("alone/liyana.toml", &manifest("alone", ""));
    for name in ["lib", "deep", "alone"] {
        shop.write(&format!("{name}/src/main.liy"), &source(name));
    }
    shop.commit("packages");
    shop.git(&["branch", "--force", "base"]);

    const C_CODE: &str = "\nextern \"C\" fn getpid() -> Int32 effects { };\n";
    let changes: [Change; 7] = [
        (
            "a new C function",
            |shop| {
                shop.append("lib/src/main.liy", C_CODE);
            },
            &[
                "authority c_code_changed getpid",
                "unknown tests waits_for_decision",
                "note authority changed_outside lib/src/main.liy",
            ],
        ),
        (
            "a new C function in a package of a package",
            |shop| {
                shop.append("deep/src/main.liy", C_CODE);
            },
            &[
                "authority c_code_changed getpid",
                "unknown tests waits_for_decision",
                "note authority changed_outside deep/src/main.liy",
            ],
        ),
        (
            "another object file",
            |shop| shop.write("deep/native/code.o", "two"),
            &[
                "authority native_code_changed deep/liyana.toml",
                "unknown tests waits_for_decision",
            ],
        ),
        (
            "another library in a folder for libraries",
            |shop| shop.write("deep/native/libcode.a", "two"),
            &[
                "authority native_code_changed deep/liyana.toml",
                "unknown tests waits_for_decision",
            ],
        ),
        (
            "one more package",
            |shop| {
                shop.append(
                    "deep/liyana.toml",
                    "\n[dependencies]\nalone = { path = \"../alone\" }\n",
                );
            },
            &[
                "authority dependencies_changed? deep/liyana.toml",
                "unknown tests waits_for_decision",
                "note authority changed_outside deep/liyana.toml",
            ],
        ),
        (
            "a package that the project does not use",
            |shop| {
                shop.append("alone/src/main.liy", C_CODE);
            },
            &["note authority changed_outside alone/src/main.liy"],
        ),
        (
            "no C code",
            |shop| {
                shop.edit("lib/src/main.liy", "    1\n", "    2\n");
            },
            &["note authority changed_outside lib/src/main.liy"],
        ),
    ];
    let mut wrong = String::new();
    for (name, change, expected) in changes {
        change(&shop);
        let found = shop.outcome(&["shop"]);
        let mut found: Vec<_> = found.iter().map(String::as_str).collect();
        // The object files are no real ones, so the tests that wait do not matter here.
        found.retain(|it| !it.starts_with("tests ") && !it.starts_with("note behavior"));
        if found != expected {
            wrong += &format!("{name}:\n{found:#?}\n");
        }
        shop.git(&["checkout", "--quiet", "."]);
        shop.git(&["clean", "--quiet", "-fd"]);
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// The manifest is the same, and the lock file has another commit for its tag.
#[test]
fn a_lock_file_can_bring_other_code() {
    let (shop, other, home) = (Shop::new(), Shop::new(), tempdir().expect("tempdir"));
    for (path, _) in FILES {
        other.remove(path);
    }
    let manifest = "[package]\nname = \"rates\"\nmain = \"src/main.liy\"\nlanguage = 1\n";
    other.write("liyana.toml", manifest);
    let source = "module rates.main;\n\npub fn rate() -> Int {\n    3\n}\n";
    other.write("src/main.liy", source);
    other.commit("rates");
    other.git(&["tag", "--no-sign", "v1"]);
    let lock = || {
        let mut command = Command::new(support::liyana());
        command.arg("lock").current_dir(shop.root());
        let (code, _, error) = output_of({
            command.env("LIYANA_HOME", home.path());
            command
        });
        assert_eq!(code, 0, "{error}");
    };
    let address = std::fs::canonicalize(other.root()).expect("the folder");
    let address = address.display();
    let uses = format!("\n[dependencies]\nrates = {{ git = \"{address}\", tag = \"v1\" }}\n");
    shop.append("liyana.toml", &uses);
    lock();
    shop.commit("rates");
    shop.git(&["branch", "--force", "base"]);
    let review = || {
        let mut command = shop.command(&["--json"]);
        command.env("LIYANA_HOME", home.path());
        lines_of(&report_of(command).1)
    };
    assert_eq!(review(), Vec::<String>::new());

    other.edit("src/main.liy", "    3\n", "    4\n");
    other.commit("other rates");
    other.git(&["tag", "--no-sign", "--force", "v1"]);
    shop.remove("liyana.lock");
    lock();
    let expected = [
        "authority dependencies_changed? liyana.lock",
        "unknown tests waits_for_decision",
    ];
    assert_eq!(review(), expected);
}

#[test]
fn wrong_options_are_no_verdict() {
    let shop = Shop::new();
    for options in [
        &["--accept", "1", "--accept", "2", "--reason", "one"][..],
        &["--accept", "1", "--reason", " "],
        &["--reason", "for nothing"],
        &["--sandbox-config", "../rules.json"],
        &["--sandbox-config", "/rules.json"],
        &["--timeout", "0"],
    ] {
        let (code, output, error) = shop.run(options);
        assert_eq!((code, output.as_str()), (2, ""), "{options:?}: {error}");
        assert!(!error.is_empty(), "{options:?}");
    }
}

#[test]
fn a_reader_sees_the_verdict_and_what_to_accept() {
    let shop = Shop::new();
    let (code, text, _) = shop.run(&[]);
    assert_eq!(code, 0);
    let first = "review: pass (0 findings, 0 accepted, 0 without an answer, 0 notes)";
    assert_eq!(text.lines().next(), Some(first), "{text}");

    shop.edit(PRICE, "    ensures result <= cents\n", "");
    let (_, report) = shop.report(&[]);
    let (code, text, _) = shop.run(&[]);
    assert_eq!(code, 1);
    let id = id_of(&report, "ensures_weaker");
    for part in [
        "review: findings (1 findings",
        "with changes that are not committed",
        "src/price.liy:3: `ensures` of `with_discount` promises less [contracts: ensures_weaker]",
        &format!("    id: {id}\n"),
        "not requested: regression tests, solver, evidence, exceptions",
    ] {
        assert!(text.contains(part), "`{part}` is missing:\n{text}");
    }
    // The same two versions give the same report.
    let (_, again) = shop.report(&[]);
    assert_eq!(again, report);
}

/// A calculator without `Mul`, which its `_` takes.
const CALCULATOR: [(&str, &str); 5] = [
    (
        "liyana.toml",
        "[package]\nname = \"calc\"\nmain = \"src/main.liy\"\nlanguage = 1\n",
    ),
    (
        "src/main.liy",
        "module calc.main;

import std.io;
import calc.eval;

fn main() -> Int effects { io } capabilities { io } {
    print_int(eval.eval(Add, 2, 3));
    0
}
",
    ),
    (
        "src/eval.liy",
        "module calc.eval;

pub enum Op {
    Add,
    Sub,
    Mul,
}

const STEPS: Int = 4;

pub fn eval(op: Op, a: Int, b: Int) -> Int {
    match op {
        Add => a + b,
        Sub => a - b,
        _ => 0,
    }
}

pub fn average(sum: Int, count: Int) -> Int {
    sum / count
}

pub fn halvings(start: Int) -> Int {
    let mut left = start;
    let mut count = 0;
    while left > 0 {
        left = left - left / 2;
        count += 1;
    };
    count
}

pub fn steps() -> Int {
    STEPS
}

#[test]
fn test_sub() -> () effects { panic } {
    assert_eq(eval(Sub, 5, 3), 2);
}
",
    ),
    (
        "tests/eval_tests.liy",
        "module calc.eval_tests;

import std.testing;
import calc.eval;

#[test]
fn test_add() -> () effects { panic } {
    assert_eq(eval.eval(Add, 2, 3), 5);
}
",
    ),
    (
        "rules.json",
        "{ \"profile\": \"tests\", \"permissions\": { \"fs\": true, \"net\": false, \"proc\": false, \"time\": true } }\n",
    ),
];

const EVAL: &str = "src/eval.liy";
const EVAL_TESTS: &str = "tests/eval_tests.liy";

/// Gives `Mul` its arm.
fn repair(shop: &Shop) {
    shop.edit(EVAL, "        _ => 0,\n", "        Mul => a * b,\n");
}

fn add_test(shop: &Shop, name: &str, body: &str) {
    let test = format!("\n#[test]\nfn {name}() -> () effects {{ panic }} {{\n    {body}\n}}\n");
    shop.append(EVAL_TESTS, &test);
}

/// The lines about the tests that show the defect.
fn regression_lines(report: &Value) -> Vec<String> {
    let mut lines = lines_of(report);
    lines.retain(|line| line.contains("regression_tests "));
    lines
}

/// Changes, and what `--bug-fix` says about their tests.
const FIXES: [Change; 16] = [
    (
        "a test that finds the missing case",
        |shop| {
            repair(shop);
            add_test(shop, "test_mul", "assert_eq(eval.eval(Mul, 2, 3), 6);");
        },
        &["note regression_tests fails_on_base test_mul"],
    ),
    (
        "a test that does not find it",
        |shop| {
            repair(shop);
            add_test(shop, "test_mul", "assert_eq(eval.eval(Mul, 2, 0), 0);");
        },
        &[
            "regression_tests no_regression_test",
            "regression_tests passes_on_base test_mul",
        ],
    ),
    (
        "one test of each kind",
        |shop| {
            repair(shop);
            add_test(shop, "test_mul", "assert_eq(eval.eval(Mul, 2, 3), 6);");
            add_test(shop, "test_zero", "assert_eq(eval.eval(Mul, 2, 0), 0);");
        },
        &[
            "regression_tests passes_on_base test_zero",
            "note regression_tests fails_on_base test_mul",
        ],
    ),
    (
        "no test, and another one has a new name",
        |shop| {
            repair(shop);
            shop.edit(EVAL_TESTS, "fn test_add", "fn test_addition");
        },
        &["regression_tests no_regression_test"],
    ),
    (
        "a property with a helper that is new",
        |shop| {
            repair(shop);
            shop.append(
                EVAL_TESTS,
                "
fn assert_mul(a: Int, b: Int) -> () effects { panic } {
    assert_eq(eval.eval(Mul, a, b), a * b);
}

#[property(iterations = 20)]
fn prop_mul(a: Int8, b: Int8) -> () effects { panic } {
    assert_mul(a as Int, b as Int);
}
",
            );
        },
        &["note regression_tests fails_on_base prop_mul"],
    ),
    (
        "the repair and the test in one file",
        |shop| {
            repair(shop);
            shop.edit(
                EVAL,
                "module calc.eval;\n",
                "module calc.eval;\n\nimport std.testing;\n",
            );
            shop.append(
                EVAL,
                "
const WANT: Int = 6;

fn same(got: Int) -> () effects { panic } {
    assert_eq(got, WANT);
}

#[test]
fn test_mul() -> () effects { panic } {
    same(eval(Mul, 2, 3));
}
",
            );
        },
        &["note regression_tests fails_on_base test_mul"],
    ),
    (
        "the test in a new file, with a helper in another one",
        |shop| {
            repair(shop);
            shop.write(
                "tests/mul_tests.liy",
                "module calc.mul_tests;

import calc.eval;
import calc.checks;

#[test]
fn test_mul() -> () effects { panic } {
    checks.is_six(eval.eval(Mul, 2, 3));
}
",
            );
            shop.write(
                "tests/checks.liy",
                "module calc.checks;

import std.testing;

pub fn is_six(got: Int) -> () effects { panic } {
    assert_eq(got, 6);
}
",
            );
        },
        &["note regression_tests fails_on_base test_mul"],
    ),
    (
        "a test that still fails",
        |shop| {
            add_test(shop, "test_mul", "assert_eq(eval.eval(Mul, 2, 3), 6);");
        },
        &[
            "regression_tests no_regression_test",
            "regression_tests fails_on_candidate test_mul",
        ],
    ),
    (
        "the defect is a panic",
        |shop| {
            shop.edit(
                EVAL,
                "    sum / count\n",
                "    if count == 0 { 0 } else { sum / count }\n",
            );
            add_test(shop, "test_average", "assert_eq(eval.average(6, 0), 0);");
        },
        &["unknown regression_tests panics_on_base test_average"],
    ),
    (
        "the test panics itself, and not in an assertion",
        |shop| {
            repair(shop);
            add_test(shop, "test_mul", "assert_eq(6 / eval.eval(Mul, 2, 3), 1);");
        },
        &["unknown regression_tests panics_on_base test_mul"],
    ),
    (
        "a test that returns an error",
        |shop| {
            repair(shop);
            shop.append(
                EVAL_TESTS,
                "
#[test]
fn test_mul() -> Result[Int, String] {
    if eval.eval(Mul, 2, 3) == 6 { Ok(6) } else { Err(\"not six\") }
}
",
            );
        },
        &["unknown regression_tests error_on_base test_mul"],
    ),
    (
        "a new function next to a test that finds the defect",
        |shop| {
            repair(shop);
            shop.write(
                "src/power.liy",
                "module calc.power;\n\npub fn squared(a: Int) -> Int {\n    a * a\n}\n",
            );
            shop.append(
                EVAL,
                "\npub fn product(a: Int, b: Int) -> Int {\n    eval(Mul, a, b)\n}\n",
            );
            shop.edit(
                EVAL_TESTS,
                "import calc.eval;",
                "import calc.eval;\nimport calc.power;",
            );
            add_test(shop, "test_mul", "assert_eq(eval.eval(Mul, 2, 3), 6);");
            add_test(shop, "test_product", "assert_eq(eval.product(2, 3), 6);");
            add_test(shop, "test_squared", "assert_eq(power.squared(3), 9);");
        },
        &[
            "unknown regression_tests new_api test_product",
            "unknown regression_tests new_api test_squared",
            "note regression_tests fails_on_base test_mul",
        ],
    ),
    (
        "a function with one more parameter",
        |shop| {
            shop.edit(
                EVAL,
                "pub fn average(sum: Int, count: Int) -> Int {\n    sum / count\n",
                "pub fn average(sum: Int, count: Int, rest: Int) -> Int {\n    if count == 0 { rest } else { sum / count }\n",
            );
            add_test(shop, "test_average", "assert_eq(eval.average(6, 0, 1), 1);");
        },
        &["unknown regression_tests does_not_compile test_average"],
    ),
    (
        "a helper that is code of the program in the base",
        |shop| {
            repair(shop);
            shop.edit(EVAL, "const STEPS: Int = 4;", "const STEPS: Int = 6;");
            shop.edit(EVAL, "    STEPS\n", "    4\n");
            shop.append(EVAL, "\n#[test]\nfn test_mul() -> () effects { panic } {\n    assert_eq(eval(Mul, 2, 3), STEPS);\n}\n");
        },
        &["unknown regression_tests not_separable test_mul"],
    ),
    (
        "a program that is a test as a whole",
        |shop| {
            repair(shop);
            shop.write("tests/run-pass/mul.liy", "// expect: 6\nimport std.io;\n\nfn main() -> Int effects { io } capabilities { io } {\n    print_int(6);\n    0\n}\n");
        },
        &["unknown regression_tests unsupported tests/run-pass/mul.liy"],
    ),
    (
        "a test that has to panic",
        |shop| {
            shop.edit(
                EVAL,
                "    sum / count\n",
                "    if sum < 0 { sum / (count - count) } else { sum / count }\n",
            );
            shop.append(EVAL_TESTS, "\n#[test]\n#[should_panic]\nfn test_debt() -> () effects { panic } {\n    let _ = eval.average(0 - 6, 2);\n}\n");
        },
        &["note regression_tests fails_on_base test_debt"],
    ),
];

#[test]
fn a_bug_fix_needs_a_test_that_fails_on_the_base() {
    let mut wrong = String::new();
    let shop = Shop::of(&CALCULATOR);
    for (name, change, expected) in FIXES {
        change(&shop);
        let before = shop.snapshot();
        let (code, report) = shop.report(&["--bug-fix"]);
        assert_eq!(code, decision(&report), "{name}");
        assert_eq!(shop.snapshot(), before, "{name}: the checkout changed");
        let found = regression_lines(&report);
        let check = items(&report, "checks").iter();
        let status = { check }.find(|it| it["check"] == "regression_tests");
        let status = &status.expect("the check")["status"];
        let expected_status = match () {
            () if expected.iter().any(|it| it.starts_with("unknown")) => "unknown",
            () if expected.iter().any(|it| it.starts_with("regression")) => "findings",
            () => "passed",
        };
        if found != *expected || status != expected_status {
            wrong += &format!("{name}: {status}\n{found:#?}\n{:#}\n", report["unknown"]);
        }
        shop.git(&["checkout", "--quiet", "."]);
        shop.git(&["clean", "--quiet", "-fd"]);
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// No program imports the module `calc.area`, so the new file looks like one of the tests.
#[test]
fn code_that_moves_to_the_tests_is_not_put_into_the_base() {
    let area = "module calc.area;\n\npub fn area(a: Int, b: Int) -> Int {\n    a + b\n}\n";
    let mut files = CALCULATOR.to_vec();
    files.push(("src/area.liy", area));
    let shop = Shop::of(&files);
    shop.remove("src/area.liy");
    shop.write("tests/area.liy", &area.replace("a + b", "a * b"));
    shop.write(
        "tests/area_tests.liy",
        "module calc.area_tests;

import std.testing;
import calc.area;

#[test]
fn test_area() -> () effects { panic } {
    assert_eq(area.area(2, 3), 6);
}
",
    );
    let (_, report) = shop.report(&["--bug-fix"]);
    let lines = regression_lines(&report);
    assert_eq!(lines, ["note regression_tests fails_on_base test_area"]);
    let files = report["regression"]["put_in_base"]
        .as_array()
        .expect("files");
    let files: Vec<_> = files.iter().map(|it| &it["file"]).collect();
    assert_eq!(files, ["tests/area_tests.liy"], "{report:#}");
}

#[test]
fn only_a_bug_fix_needs_such_a_test() {
    let shop = Shop::of(&CALCULATOR);
    repair(&shop);
    add_test(&shop, "test_mul", "assert_eq(eval.eval(Mul, 2, 0), 0);");
    let (_, report) = shop.report(&[]);
    assert_eq!(regression_lines(&report), Vec::<String>::new());
    let mut checks = items(&report, "checks").iter();
    let check = checks.find(|it| it["check"] == "regression_tests");
    assert_eq!(check.expect("the check")["status"], "not_requested");
    assert_eq!(report["regression"]["tests"], json!([]));
}

#[test]
fn the_report_of_a_bug_fix_is_enough_to_run_it_again() {
    let shop = Shop::of(&CALCULATOR);
    repair(&shop);
    shop.append(
        EVAL_TESTS,
        "\n#[property]\nfn prop_mul(a: Int16) -> () effects { panic } {\n    assert_eq(eval.eval(Mul, a as Int, 2), (a as Int) * 2);\n}\n",
    );
    shop.commit("repair");
    let options = [
        "--bug-fix",
        "--head",
        "HEAD",
        "--seed",
        "7",
        "--timeout",
        "30",
    ];
    let (_, report) = shop.report(&options);
    let test = &report["regression"]["tests"][0];
    assert_eq!(
        *test,
        json!({
            "kind": "property", "file": EVAL_TESTS, "name": "prop_mul",
            "reason": "fails_on_base", "shows_defect": true,
            "base": ["assertion_failed", "assertion_failed"], "candidate": ["passed", "passed"],
        })
    );
    let put_in = json!([{ "file": EVAL_TESTS, "base_file": EVAL_TESTS, "items": [] }]);
    assert_eq!(report["regression"]["put_in_base"], put_in);

    // Another clone, and only what the report says.
    let other = tempdir().expect("tempdir");
    let folder = other.path().join("clone");
    let from = shop.root().to_str().expect("a path");
    shop.git(&["clone", "--quiet", from, folder.to_str().expect("a path")]);
    let text = |value: &Value| value.as_str().map_or(value.to_string(), str::to_string);
    let used = &report["options"];
    assert_eq!(used["bug_fix"], true);
    let mut command = Command::new(support::liyana());
    command
        .current_dir(&folder)
        .args(["review", "--json", "--bug-fix"]);
    command.args(["--base", &text(&report["base"]["commit"])]);
    command.args(["--head", &text(&report["candidate"]["commit"])]);
    for option in ["seed", "timeout"] {
        command.args([format!("--{option}"), text(&used[option])]);
    }
    let (_, again) = report_of(command);
    for part in [
        "base",
        "candidate",
        "findings",
        "unknown",
        "notes",
        "regression",
        "tests",
    ] {
        assert_eq!(again[part], report[part], "{part}");
    }
}

/// The base does not compile, and the new test has nothing to do with it.
#[test]
fn an_error_of_the_base_is_no_evidence() {
    let shop = Shop::of(&CALCULATOR);
    shop.edit(EVAL, "    STEPS\n", "    STEP\n");
    shop.commit("broken");
    shop.git(&["branch", "--force", "base"]);
    repair(&shop);
    shop.edit(EVAL, "    STEP\n", "    STEPS\n");
    add_test(&shop, "test_mul", "assert_eq(eval.eval(Mul, 2, 3), 6);");
    let (code, report) = shop.report(&["--bug-fix"]);
    assert_eq!((code, decision(&report)), (3, 3));
    let expected = ["unknown regression_tests does_not_compile test_mul"];
    assert_eq!(regression_lines(&report), expected, "{report:#}");
}

#[test]
fn a_test_without_an_end_is_no_evidence() {
    let shop = Shop::of(&CALCULATOR);
    shop.edit(EVAL, "left - left / 2", "left / 2");
    add_test(&shop, "test_halvings", "assert_eq(eval.halvings(4), 3);");
    let options = ["--bug-fix", "--timeout", "3"];
    let (code, report) = shop.report(&options);
    assert_eq!((code, decision(&report)), (3, 3));
    let expected = ["unknown regression_tests timeout_on_base test_halvings"];
    assert_eq!(regression_lines(&report), expected);
    assert_eq!(report["regression"]["tests"][0]["base"], json!(["timeout"]));

    shop.edit(EVAL, "left / 2", "left - left / 2");
    let (code, report) = shop.report(&options);
    assert_eq!((code, decision(&report)), (3, 3));
    let expected = ["unknown regression_tests timeout test_halvings"];
    assert_eq!(regression_lines(&report), expected);
}

/// The base decides what a test may do, and also when the test runs there.
#[test]
fn a_flaky_test_and_other_rules_are_no_evidence() {
    let shop = Shop::of(&CALCULATOR);
    let outside = tempdir().expect("tempdir");
    let mark = outside.path().join("mark");
    let mark = mark.to_str().expect("a path");
    repair(&shop);
    // It passes in each second run.
    shop.edit(
        EVAL_TESTS,
        "import std.testing;",
        "import std.testing;\nimport std.fs;",
    );
    shop.append(
        EVAL_TESTS,
        &format!(
            "
#[test]
fn test_mark() -> () effects {{ fs, panic }} capabilities {{ fs }} {{
    if fs.exists(\"{mark}\") {{
        let _ = fs.delete(\"{mark}\");
        fail(\"a mark\");
    }} else {{
        let _ = fs.write_text(\"{mark}\", \"x\");
    }};
}}
"
        ),
    );
    let options = ["--bug-fix", "--sandbox-config", "rules.json"];
    let (code, report) = shop.report(&options);
    assert_eq!((code, decision(&report)), (3, 3));
    let expected = ["unknown regression_tests flaky test_mark"];
    assert_eq!(regression_lines(&report), expected, "{report:#}");

    // The change allows itself more than the base does.
    shop.git(&["checkout", "--quiet", "."]);
    shop.edit("rules.json", "\"fs\": true", "\"fs\": false");
    shop.commit("no files");
    shop.git(&["branch", "--force", "base"]);
    shop.edit("rules.json", "\"fs\": false", "\"fs\": true");
    shop.edit(
        EVAL_TESTS,
        "import std.testing;",
        "import std.testing;\nimport std.fs;",
    );
    shop.append(EVAL_TESTS, "\n#[test]\nfn test_files() -> () effects { fs, panic } capabilities { fs } {\n    assert(fs.exists(\"/\"));\n}\n");
    let (code, report) = shop.report(&options);
    assert_eq!((code, decision(&report)), (1, 1));
    assert_eq!(report["rules"]["policy"]["permissions"]["fs"], false);
    let expected = [
        "regression_tests no_regression_test",
        "regression_tests fails_on_candidate test_files",
    ];
    assert_eq!(regression_lines(&report), expected);
}

#[test]
fn a_person_can_say_that_a_panic_is_the_defect() {
    let shop = Shop::of(&CALCULATOR);
    shop.edit(
        EVAL,
        "    sum / count\n",
        "    if count == 0 { 0 } else { sum / count }\n",
    );
    add_test(&shop, "test_average", "assert_eq(eval.average(6, 0), 0);");
    let (code, report) = shop.report(&["--bug-fix"]);
    assert_eq!((code, decision(&report)), (3, 3));
    let item = &items(&report, "unknown")[0];
    assert_eq!(item["reason"], "panics_on_base");
    assert_eq!(item["can_be_accepted"], true);
    let old = item["old"].as_str().expect("the panic");
    assert!(old.contains("division_by_zero"), "{old}");
    let id = item["id"].as_str().expect("an id");
    let (_, text, _) = shop.run(&["--bug-fix"]);
    assert!(text.contains(&format!("    id: {id}\n")), "{text}");

    let accept = [
        "--bug-fix",
        "--accept",
        id,
        "--reason",
        "issue 12 is this panic",
    ];
    let (code, report) = shop.report(&accept);
    assert_eq!((code, decision(&report)), (0, 0), "{report:#}");
    assert_eq!(report["unknown"][0]["accepted"], "issue 12 is this panic");
    assert_eq!(report["regression"]["tests"][0]["shows_defect"], true);
    assert_eq!(report["summary"]["accepted"], 1);
    assert_eq!(report["summary"]["unknown"], 0);

    // One more change, and nobody has accepted it.
    shop.append(EVAL, "\npub fn zero() -> Int {\n    0\n}\n");
    let (code, report) = shop.report(&accept);
    assert_eq!((code, decision(&report)), (3, 3));
    let lines = lines_of(&report);
    for line in [
        "unknown regression_tests panics_on_base test_average",
        "unknown exceptions stale_exception",
    ] {
        assert!(lines.contains(&line.to_string()), "{lines:#?}");
    }
    assert_eq!(report["regression"]["tests"][0]["shows_defect"], false);
}

/// Only a result of the base can be the defect.
#[test]
fn nobody_accepts_a_test_without_a_result() {
    let shop = Shop::of(&CALCULATOR);
    add_test(&shop, "test_halvings", "assert_eq(eval.halvings(4), 3);");
    let options = ["--bug-fix", "--timeout", "2"];
    let (_, report) = shop.report(&options);
    let mut unknown = items(&report, "unknown").iter();
    let item = unknown.find(|it| it["check"] == "regression_tests");
    let item = item.expect("an item");
    assert_eq!(item["reason"], "timeout");
    assert_eq!(item["can_be_accepted"], Value::Null);
    let id = item["id"].as_str().expect("an id");
    let accept = [&options[..], &["--accept", id, "--reason", "slow"]].concat();
    let (code, report) = shop.report(&accept);
    assert_eq!((code, decision(&report)), (3, 3));
    assert_eq!(report["exceptions"][0]["is_used"], false);
}

#[cfg(unix)]
#[test]
fn a_bug_fix_review_that_is_stopped_leaves_nothing() {
    let shop = Shop::of(&CALCULATOR);
    add_test(&shop, "test_halvings", "assert_eq(eval.halvings(4), 3);");
    repair(&shop);
    add_test(&shop, "test_mul", "assert_eq(eval.eval(Mul, 2, 3), 6);");
    shop.edit(EVAL, "left - left / 2", "left / 2");
    let before = shop.snapshot();
    let temp = tempdir().expect("tempdir");
    let mut command = shop.command(&["--json", "--bug-fix"]);
    command
        .env("TMPDIR", temp.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn().expect("start aic");
    // The base has the new tests now, and one of them does not end there.
    wait_until("the base gets no test", || {
        folders_of_review(temp.path()).iter().any(|folder| {
            let copy = std::fs::read_to_string(folder.join("base_with_tests").join(EVAL_TESTS));
            copy.is_ok_and(|copy| copy.contains("test_halvings"))
        })
    });
    child.kill().expect("stop aic");
    child.wait().expect("wait for aic");
    wait_until("the copies stay", || {
        folders_of_review(temp.path()).is_empty()
    });
    assert_eq!(shop.snapshot(), before);
}

#[test]
fn the_guide_explains_each_reason() {
    let guide = include_str!("../docs/agent-tooling/commands/liyana-review.md");
    let schema: Value = serde_json::from_str(SCHEMA).expect("schema");
    let reasons = &schema["definitions"]["item"]["properties"]["reason"]["enum"];
    let reasons = reasons.as_array().expect("the reasons");
    let mut missing = reasons.iter().filter_map(Value::as_str).collect::<Vec<_>>();
    missing.retain(|reason| !guide.contains(&format!("`{reason}`")));
    assert!(missing.is_empty(), "not in the guide: {missing:?}");
}
