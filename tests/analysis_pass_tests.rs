//! How often a command compiles and analyzes a program (#710). One request asks for each
//! analysis of a program once, and one without `--ownership` pays for no costs.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

mod support;

const MAIN: &str = "module shop.main;\n\nimport std.vec;\nimport shop.price;\n\n\
                    fn main() -> Int { price.total([1, 2, 3]) - 9 }\n";

/// `ATTRIBUTE` is in the place of the promise, and `BODY` in that of the result of `last`.
const PRICE: &str = "module shop.price;\n\nimport std.string;\nimport std.vec;\n\n\
                     ATTRIBUTE\n\
                     pub fn last(all: Vec[Int]) -> Int { BODY }\n\n\
                     pub fn first[T](all: Vec[T]) -> T { all[0] }\n\n\
                     pub fn total(all: Vec[Int]) -> Int {\n    \
                         let twice = [all, all];\n    \
                         last(all) + first(all) + first([5]) + twice.len() - 2\n}\n";

/// A body without a request for memory, and one with it.
const FREE: &str = "all[all.len() - 1]";
const COSTLY: &str = "f\"{all[0]}\".len() + 2";

struct Shop {
    folder: TempDir,
    attribute: &'static str,
}

impl Shop {
    /// A commit with a package. `last` has the attribute and a body that keeps the promise.
    fn new(attribute: &'static str) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let shop = Self { folder, attribute };
        fs::create_dir(shop.root().join("src")).expect("make a folder");
        let manifest = "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\nlanguage = 1\n";
        shop.write("liyana.toml", manifest);
        shop.write("src/main.liy", MAIN);
        shop.set_body(FREE);
        shop.git(&["init", "--quiet"]);
        shop.commit("base");
        shop
    }

    fn root(&self) -> &Path {
        self.folder.path()
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.root().join(name), text).expect("write a file");
    }

    fn set_body(&self, body: &str) {
        let text = PRICE.replace("ATTRIBUTE", self.attribute);
        self.write("src/price.liy", &text.replace("BODY", body));
    }

    fn git(&self, args: &[&str]) {
        let user = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
        let output = Command::new("git")
            .args(user)
            .args(["-c", "commit.gpgsign=false", "-c", "maintenance.auto=false"])
            .args(args)
            .current_dir(self.root())
            .output()
            .expect("run git");
        assert!(output.status.success(), "{output:?}");
    }

    fn commit(&self, name: &str) {
        self.git(&["add", "."]);
        self.git(&["commit", "--quiet", "-m", name]);
        self.git(&["branch", name]);
    }

    /// The output of a command, and how often it did each analysis.
    fn run(&self, args: &[&str]) -> (Output, Passes) {
        let folder = tempfile::tempdir().expect("a folder");
        let events = folder.path().join("events.jsonl");
        let output = Command::new(support::liyana())
            .args(args)
            .current_dir(self.root())
            .env("LIYANA_TELEMETRY_PATH", &events)
            .output()
            .expect("run aic");
        let text = fs::read_to_string(events).expect("the events");
        let mut count = BTreeMap::<String, usize>::new();
        for event in text.lines() {
            let event: Value = serde_json::from_str(event).expect("an event");
            if event["kind"] == "phase" {
                let [command, phase] = ["command", "phase"].map(|key| event[key].as_str());
                let name = format!("{}.{}", command.unwrap(), phase.unwrap());
                *count.entry(name).or_default() += 1;
            }
        }
        let of = |name: &str| count.get(name).copied().unwrap_or_default();
        assert_eq!(of("lowering.call_plan"), of("codegen.llvm_emit"));
        assert_eq!(of("cost.summaries"), of("codegen.llvm_emit"));
        let passes = Passes {
            frontend: of("frontend.typecheck"),
            ownership: of("ownership.analyze_data"),
            costs: of("cost.summaries"),
        };
        (output, passes)
    }

    fn passes(&self, args: &[&str]) -> Passes {
        let (output, passes) = self.run(args);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        passes
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Passes {
    frontend: usize,
    /// Which values get a second owner, and what a function does with its parameters.
    ownership: usize,
    /// The plan of the calls, the code for LLVM and the way through it.
    costs: usize,
}

fn passes(frontend: usize, ownership: usize, costs: usize) -> Passes {
    Passes {
        frontend,
        ownership,
        costs,
    }
}

/// The base and the candidate need one analysis each, also when the promise is broken,
/// repaired and back at the start.
#[test]
fn a_review_analyzes_each_version_once() {
    let states = [
        ("all[0] + all.len() - 1", false),
        (COSTLY, true),
        ("all[0] + 2", false),
        (FREE, false),
    ];
    for attribute in ["", "#[no_alloc]", "#[no_copy]"] {
        let shop = Shop::new(attribute);
        let has_promise = !attribute.is_empty();
        let review = || shop.run(&["review", "--base", "base", "--json"]);
        for (body, is_costly) in states {
            shop.set_body(body);
            let (output, found) = review();
            let text = String::from_utf8_lossy(&output.stdout);
            let is_broken = has_promise && is_costly;
            assert_eq!(text.contains("\"E138"), is_broken, "{attribute}: {text}");
            // Nobody asks about ownership in a program with errors.
            let ownership = if is_broken { 1 } else { 2 };
            let costs = if has_promise { 2 } else { 0 };
            assert_eq!(found, passes(2, ownership, costs), "{attribute} {body}");
        }

        // Another file that starts a program has its own instances and its own calls.
        shop.write("src/tool.liy", &MAIN.replace("shop.main", "shop.tool"));
        shop.commit("two");
        shop.set_body("all[0] + 2 + all.len() - all.len()");
        let costs = if has_promise { 4 } else { 0 };
        let found = shop.run(&["review", "--base", "two", "--json"]).1;
        assert_eq!(found, passes(4, 4, costs), "{attribute}");
    }
}

#[test]
fn a_semantic_diff_analyzes_each_version_once() {
    let shop = Shop::new("");
    let old = shop.root().join("old.liy");
    let text = "module old;\n\nfn main() -> Int { 0 }\n";
    fs::write(&old, text).expect("write a file");
    shop.write("new.liy", &text.replace("old", "new"));
    let found = shop.run(&["diff", "--semantic", "old.liy", "new.liy"]).1;
    assert_eq!(found, passes(2, 2, 0));
}

#[test]
fn an_agent_request_analyzes_the_program_once() {
    let context = ["context", "--json", "--for", "function", "last"];
    let query = ["query", "--json", "--name", "last"];
    for (attribute, promise) in [("", 0), ("#[no_alloc]", 1), ("#[no_copy]", 1)] {
        let shop = Shop::new(attribute);
        for body in [FREE, COSTLY] {
            shop.set_body(body);
            let is_broken = body == COSTLY && promise == 1;
            for request in [&context[..], &query] {
                let without = shop.passes(request);
                let more = [request, &["--ownership"]].concat();
                let with = shop.passes(&more);
                if is_broken {
                    // It has no modes, so the request tries the file alone.
                    assert_eq!(without, passes(2, 0, 2), "{request:?} {attribute}");
                    assert_eq!(with, passes(2, 1, 2), "{more:?} {attribute}");
                    continue;
                }
                // The check of the promise needs the costs, and nothing more is asked.
                assert_eq!(without, passes(1, 1, promise), "{request:?} {attribute}");
                assert_eq!(with, passes(1, 1, 1), "{more:?} {attribute}");
            }
        }
    }
}

/// `--project src/price.liy` names a file. The program of the project has all answers for it.
#[test]
fn a_query_for_a_file_of_the_program_compiles_it_once() {
    let shop = Shop::new("#[no_alloc]");
    for more in [&[][..], &["--ownership"]] {
        let query = |project| {
            let args = ["query", "--json", "--name", "last", "--project", project];
            let (output, found) = shop.run(&[&args, more].concat());
            assert_eq!(found, passes(1, 1, 1), "{project} {more:?}");
            let mut answer: Value = serde_json::from_slice(&output.stdout).expect("JSON");
            assert_eq!(answer["symbols"].as_array().map(Vec::len), Some(1));
            answer["symbols"].take()
        };
        let answer = query(".");
        for file in ["src/main.liy", "src/price.liy"] {
            assert_eq!(query(file), answer, "{file} {more:?}");
        }
    }
    // The program of the project does not have this file.
    shop.write(
        "src/other.liy",
        "module shop.other;\n\nfn one(a: Int) -> Int { a }\n",
    );
    let args = ["query", "--name", "one", "--ownership", "--project"];
    let found = shop.passes(&[&args[..], &["src/other.liy"]].concat());
    assert_eq!(found, passes(2, 2, 2));
}
