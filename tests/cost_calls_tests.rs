//! What a function costs together with the functions that it calls, see
//! `docs/adr/0004-cost-model.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use liyana::codegen::{ArtifactKind, LinkOptions};
use liyana::cost::events::Trace;
use liyana::cost::model::{Costs, Operation, Unknown};
use liyana::cost::summary::{Answer, Fact, Summaries, Witness, MOST_STEPS};
use liyana::cost::{analyze, Settings};
use liyana::driver::has_errors;
use tempfile::TempDir;

mod support;

use support::library::driver::run_frontend;

use Operation::{Allocate, Copy, CrossThread, Free, Release, Retain};

/// A package with the text of its files, by their paths below `src`.
struct Package {
    folder: TempDir,
}

impl Package {
    fn new(files: &[(&str, &str)]) -> Self {
        let package = Self {
            folder: tempfile::tempdir().expect("a folder"),
        };
        let manifest =
            "[package]\nname = \"costs\"\nversion = \"0.1.0\"\nmain = \"src/main.aic\"\n";
        fs::write(package.folder.path().join("aic.toml"), manifest).expect("write the manifest");
        for (path, text) in files {
            package.write(path, text);
        }
        package
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.folder.path().join("src").join(path);
        fs::create_dir_all(file.parent().expect("a folder")).expect("make the folder");
        fs::write(file, text).expect("write the file");
    }

    fn main(&self) -> PathBuf {
        self.folder.path().join("src/main.aic")
    }

    fn costs(&self) -> Summaries {
        self.costs_for(ArtifactKind::Exe, false)
    }

    fn costs_for(&self, artifact: ArtifactKind, is_wasm: bool) -> Summaries {
        costs_of(&self.main(), artifact, is_wasm)
    }
}

fn costs_of(file: &Path, artifact: ArtifactKind, is_wasm: bool) -> Summaries {
    costs_with_link(file, artifact, is_wasm, &LinkOptions::default())
}

fn costs_with_link(
    file: &Path,
    artifact: ArtifactKind,
    is_wasm: bool,
    link: &LinkOptions,
) -> Summaries {
    let front = run_frontend(file).expect("read the program");
    assert!(!has_errors(&front.diagnostics), "{:#?}", front.diagnostics);
    let settings = Settings {
        artifact,
        link,
        is_wasm,
    };
    let summaries = analyze(&front, &settings).expect("generate the code");
    assert_eq!(summaries.trace().problems, Vec::<String>::new());
    summaries
}

fn costs(source: &str) -> Summaries {
    Package::new(&[("main.aic", source)]).costs()
}

/// The one instance of `function`.
fn symbol<'a>(summaries: &'a Summaries, function: &'a str) -> &'a str {
    let mut found = summaries.instances(move |source| source.function == function);
    let symbol = found
        .next()
        .unwrap_or_else(|| panic!("no code for `{function}`"));
    assert_eq!(
        found.next(),
        None,
        "`{function}` has more than one instance"
    );
    symbol
}

fn answer(summaries: &Summaries, function: &str, operation: Operation) -> Answer {
    summaries.answer(symbol(summaries, function), operation)
}

fn is_absent(summaries: &Summaries, function: &str, operation: Operation) -> bool {
    answer(summaries, function, operation) == Answer::Absent
}

fn possible(summaries: &Summaries, function: &str, operation: Operation) -> Witness {
    match answer(summaries, function, operation) {
        Answer::Possible(witness) => witness,
        other => panic!("{} of `{function}`: {other:?}", operation.name()),
    }
}

fn unknown(summaries: &Summaries, function: &str, operation: Operation) -> BTreeSet<Unknown> {
    match answer(summaries, function, operation) {
        Answer::Unknown(reasons) => reasons.into_keys().collect(),
        other => panic!("{} of `{function}`: {other:?}", operation.name()),
    }
}

/// `main.aic:4 wrap` for each step.
fn places(witness: &Witness) -> Vec<String> {
    let steps = witness.steps.iter();
    steps
        .map(|step| {
            let file = Path::new(&step.source.file).file_name();
            let file = file.expect("a file").to_string_lossy().into_owned();
            let (line, _) = step.place.expect("a place");
            format!("{file}:{line} {}", step.source.function)
        })
        .collect()
}

const LABEL_THAT_ALLOCATES: &str = r#"module text.label;

import std.string;

pub fn of(number: Int) -> Int {
    inner(number)
}

fn inner(number: Int) -> Int {
    f"label {number}".len()
}
"#;

const LABEL_WITHOUT: &str = r#"module text.label;

pub fn of(number: Int) -> Int {
    inner(number)
}

fn inner(number: Int) -> Int {
    number + 6
}
"#;

const USE_OF_LABEL: &str = r#"import text.label;

fn wrap(number: Int) -> Int {
    label.of(number)
}

fn other(number: Int) -> Int {
    number * 2
}

fn main() -> Int {
    wrap(1) + other(1)
}
"#;

#[test]
fn a_wrapper_has_the_costs_of_a_function_in_another_module() {
    let package = Package::new(&[
        ("main.aic", USE_OF_LABEL),
        ("text/label.aic", LABEL_THAT_ALLOCATES),
    ]);
    let summaries = package.costs();
    let expected = ["main.aic:4 wrap", "label.aic:6 of", "label.aic:10 inner"];
    assert_eq!(places(&possible(&summaries, "wrap", Allocate)), expected);
    assert_eq!(places(&possible(&summaries, "main", Allocate)).len(), 4);
    assert!(is_absent(&summaries, "other", Allocate));
    // The same program has the same answers.
    let again = package.costs();
    for operation in [Allocate, Copy, Free] {
        let answers = [&summaries, &again].map(|costs| answer(costs, "main", operation));
        assert_eq!(answers[0], answers[1]);
    }

    package.write("text/label.aic", LABEL_WITHOUT);
    let after = package.costs();
    for function in ["main", "wrap", "of", "inner"] {
        assert!(is_absent(&after, function, Allocate), "{function}");
    }
}

#[test]
fn functions_that_call_each_other_have_the_same_costs() {
    let summaries = costs(
        r#"import std.string;

fn is_even(n: Int) -> Bool { if n == 0 { true } else { is_odd(n - 1) } }
fn is_odd(n: Int) -> Bool { if n == 0 { false } else { is_even(n - 1) } }

fn first(n: Int) -> Int { if n <= 0 { 0 } else { second(n - 1) } }
fn second(n: Int) -> Int { if n <= 0 { 0 } else { third(n - 1) } }
fn third(n: Int) -> Int { if n <= 0 { f"{n}".len() } else { first(n - 1) } }

fn main() -> Int {
    if is_even(4) { first(5) } else { 1 }
}
"#,
    );
    for function in ["is_even", "is_odd"] {
        assert_eq!(
            summaries.costs(symbol(&summaries, function)),
            Some(Costs::default())
        );
    }
    let steps = ["first", "second", "third"].map(|function| {
        let witness = possible(&summaries, function, Allocate);
        assert_eq!(witness.left_out, 0);
        witness.steps.len()
    });
    assert_eq!(steps, [3, 2, 1]);
}

const FUNCTION_VALUES: &str = r#"import std.string;

fn twice(f: Fn(Int) -> Int, x: Int) -> Int { f(f(x)) }
fn hand_on(f: Fn(Int) -> Int) -> Int { twice(f, 1) }
fn plain(x: Int) -> Int { x + 1 }
fn text(x: Int) -> Int { f"{x}".len() }

fn with_plain() -> Int { twice(plain, 1) + hand_on(|x: Int| -> Int { x * 2 }) }
fn with_text() -> Int { hand_on(text) }
fn with_both(is_text: Bool) -> Int {
    let f: Fn(Int) -> Int = if is_text { text } else { plain };
    twice(f, 1)
}

fn main() -> Int { with_plain() + with_text() + with_both(false) }
"#;

/// The caller knows which function it hands over. The function that gets it can have
/// any of them.
#[test]
fn a_function_value_costs_what_its_function_does() {
    let summaries = costs(FUNCTION_VALUES);
    for operation in [Allocate, Copy] {
        assert!(is_absent(&summaries, "with_plain", operation));
    }
    for function in ["with_text", "with_both", "twice", "hand_on", "main"] {
        let witness = possible(&summaries, function, Copy);
        let last = witness.steps.last().expect("a step");
        assert_eq!(last.source.function, "text", "{function}");
    }
}

#[test]
fn a_function_value_in_a_library_is_unknown() {
    let library =
        |source: &str| Package::new(&[("main.aic", source)]).costs_for(ArtifactKind::Lib, false);
    let hidden = library(FUNCTION_VALUES);
    assert_eq!(
        unknown(&hidden, "twice", CrossThread),
        BTreeSet::from([Unknown::FunctionValue])
    );
    assert!(is_absent(&hidden, "with_plain", Allocate));

    // C code hands the function value over, so `twice` also releases what it keeps.
    let open = library(&FUNCTION_VALUES.replace("fn twice", "pub fn twice"));
    for function in ["twice", "with_plain"] {
        let reasons = unknown(&open, function, CrossThread);
        assert!(reasons.contains(&Unknown::Contents), "{function}");
    }
}

/// Without `main`, nobody knows who calls the functions of the package.
#[test]
fn a_function_value_in_a_module_without_main_is_unknown() {
    let summaries = costs("pub fn twice(f: Fn(Int) -> Int, x: Int) -> Int { f(f(x)) }\n");
    assert_eq!(
        unknown(&summaries, "twice", Allocate),
        BTreeSet::from([Unknown::FunctionValue])
    );
}

/// The C code can hand any function over, although the program has a `main`.
#[test]
fn a_function_value_from_c_code_in_a_program_is_unknown() {
    let source = FUNCTION_VALUES.replace("fn twice", "pub fn twice");
    let package = Package::new(&[("main.aic", &source)]);
    // The compiler looks for the names of its functions in the object files.
    let costs = |name: &str, content: &str| {
        let object = package.folder.path().join(name);
        fs::write(&object, content).expect("write the object file");
        let link = LinkOptions {
            objects: vec![object],
            ..LinkOptions::default()
        };
        costs_with_link(&package.main(), ArtifactKind::Exe, false, &link)
    };
    let called = costs("caller.o", "\0_aic_twice\0");
    assert!(unknown(&called, "twice", CrossThread).contains(&Unknown::FunctionValue));
    let not_called = costs("other.o", "\0_other\0");
    assert!(is_absent(&not_called, "twice", CrossThread));
}

/// Each function replaces a value, so it releases the old one and does nothing else.
const RELEASED: &str = r#"
import std.string;
import std.vec;

struct Order { name: String, tags: Vec[String] }
struct Lease { id: Int, name: String }
trait Drop[T] { fn drop(self: T) -> (); }
impl Drop[Lease] {
    fn drop(self: Lease) -> () { let _id = self.id; }
}
enum Tree { Leaf(String), Node(Vec[Tree]) }
struct Deep { run: Fn(Int) -> Int }

fn texts(old: Vec[String], next: Vec[String]) -> Int { let mut v = old; v = next; v.len() }
fn lists(old: Vec[Vec[String]], next: Vec[Vec[String]]) -> Int { let mut v = old; v = next; v.len() }
fn orders(old: Vec[Order], next: Vec[Order]) -> Int { let mut v = old; v = next; v.len() }
fn leases(old: Vec[Lease], next: Vec[Lease]) -> Int { let mut v = old; v = next; v.len() }
fn trees(old: Vec[Tree], next: Vec[Tree]) -> Int { let mut v = old; v = next; v.len() }
fn closures(old: Vec[Deep], next: Vec[Deep]) -> Int { let mut v = old; v = next; v.len() }

fn wrap(inner: Fn(Int) -> Int) -> Fn(Int) -> Int { |x: Int| -> Int { inner(x) + 1 } }

fn order(name: String) -> Order { Order { name: name, tags: vec_of(name) } }

fn main() -> Int {
    let one = "a" + int_to_string(1);
    texts(vec_of(one), vec_of(one))
        + lists(vec_of(vec_of(one)), vec_of(vec_of(one)))
        + orders(vec_of(order(one)), vec_of(order(one)))
        + leases(vec_of(Lease { id: 1, name: one }), vec_of(Lease { id: 2, name: one }))
        + trees(vec_of(Leaf(one)), vec_of(Node(vec_of(Leaf(one)))))
        + closures(vec_of(Deep { run: wrap(|x: Int| -> Int { x }) }), vec_of(Deep { run: wrap(|x: Int| -> Int { x }) }))
}
"#;

/// Beyond 128 releases inside each other, the next one waits in a list, and the list
/// needs memory. Most types cannot get there.
#[test]
fn a_release_asks_for_memory_only_when_its_type_has_no_known_end() {
    let costs = costs(RELEASED);
    for function in ["texts", "lists", "orders", "leases"] {
        assert!(is_absent(&costs, function, Allocate), "{function}");
        assert!(!is_absent(&costs, function, Free), "{function}");
    }
    for function in ["trees", "closures"] {
        let witness = possible(&costs, function, Allocate);
        assert_eq!(witness.steps.len(), 1, "{function}: {witness:?}");
    }
}

/// A type without a circle can be too deep as well.
#[test]
fn the_analysis_counts_how_deep_a_release_goes() {
    let limit = liyana::cost::runtime().nested_releases;
    let mut source = String::from("import std.vec;\n\nstruct S1 { items: Vec[String] }\n");
    for level in 2..=limit {
        source.push_str(&format!(
            "struct S{level} {{ items: Vec[S{}] }}\n",
            level - 1
        ));
    }
    // The text in the innermost one counts as a release as well.
    for level in [limit - 1, limit] {
        source.push_str(&format!(
            "fn end{level}(old: S{level}, next: S{level}) -> Int {{\n\
             \x20   let mut s = old;\n    s = next;\n    s.items.len()\n}}\n"
        ));
    }
    source.push_str("fn main() -> Int { 0 }\n");
    let costs = costs(&source);
    assert!(is_absent(&costs, &format!("end{}", limit - 1), Allocate));
    possible(&costs, &format!("end{limit}"), Allocate);
}

/// A search that stops takes all functions with the type.
#[test]
fn a_limit_of_the_search_never_hides_a_cost() {
    let count = 100;
    let mut source = String::from(
        "import std.string;\n\nfn text(x: Int) -> Int { f\"{x}\".len() }\nfn plain(x: Int) -> Int { x }\n\
         fn apply(f: Fn(Int) -> Int) -> Int { f(1) }\n",
    );
    for (name, last) in [("t", "text"), ("p", "plain")] {
        for n in 0..count {
            source.push_str(&format!(
                "fn {name}{n}() -> Fn(Int) -> Int {{ {name}{}() }}\n",
                n + 1
            ));
        }
        source.push_str(&format!(
            "fn {name}{count}() -> Fn(Int) -> Int {{ {last} }}\n"
        ));
    }
    source.push_str(&format!(
        "fn near() -> Int {{ apply(p{0}()) }}\nfn far() -> Int {{ apply(t0()) }}\n\
         fn far_and_plain() -> Int {{ apply(p0()) }}\n\
         fn main() -> Int {{ near() + far() + far_and_plain() }}\n",
        count - 1
    ));
    let summaries = costs(&source);
    assert!(is_absent(&summaries, "near", Copy));
    for function in ["far", "far_and_plain"] {
        let witness = possible(&summaries, function, Copy);
        let last = witness.steps.last().expect("a step");
        assert_eq!(last.source.function, "text", "{function}");
    }
}

const FOREIGN: &str = r#"extern "C" fn labs(x: Int) -> Int effects { };

fn distance(x: Int) -> Int { unsafe { labs(x) } }
fn apply(f: Fn(Int) -> Int, x: Int) -> Int { f(x) }
fn plain(x: Int) -> Int { x + 1 }

fn with_foreign(is_foreign: Bool) -> Int {
    let f: Fn(Int) -> Int = if is_foreign { distance } else { plain };
    apply(f, 1)
}
fn with_plain() -> Int { apply(plain, 1) }

fn main() -> Int { with_foreign(true) + with_plain() }
"#;

#[test]
fn a_stable_borrow_of_a_last_use_callback_needs_no_retain() {
    let summaries = costs(
        r#"
fn apply(f: Fn(Int) -> Int, x: Int) -> Int { f(x) }
fn inc(x: Int) -> Int { x + 1 }
fn dec(x: Int) -> Int { x - 1 }
fn choose(add: Bool) -> Int {
    let callback: Fn(Int) -> Int = if add { inc } else { dec };
    apply(callback, 1)
}
fn main() -> Int { choose(true) }
"#,
    );
    assert!(is_absent(&summaries, "choose", Retain));
}

#[test]
fn a_function_of_c_is_unknown_through_every_call() {
    let summaries = costs(FOREIGN);
    for function in ["distance", "with_foreign", "apply", "main"] {
        for operation in [Copy, Retain, CrossThread] {
            let reasons = unknown(&summaries, function, operation);
            assert_eq!(
                reasons,
                BTreeSet::from([Unknown::Extern("labs".to_string())]),
                "{function}"
            );
        }
    }
    assert!(is_absent(&summaries, "with_plain", Allocate));
    let node = symbol(&summaries, "with_foreign");
    let witness = summaries.witness(node, &Fact::Unknown(Unknown::Extern("labs".to_string())));
    let last = witness.expect("a way").steps.pop().expect("a step");
    assert_eq!(last.source.function, "distance");
}

#[test]
fn the_cost_of_a_trait_object_depends_on_the_lifetime_of_its_receiver() {
    let summaries = costs(
        r#"
trait Score { fn points(self: Self, n: Int) -> Int; }
struct Point { value: Int }
impl Score[Point] { fn points(self: Point, n: Int) -> Int { self.value + n } }
fn local(n: Int) -> Int {
    let item: dyn Score = Point { value: n };
    item.points(1)
}
fn returned(n: Int) -> dyn Score {
    let item: dyn Score = Point { value: n };
    item
}
fn main() -> Int { local(20) + returned(20).points(1) }
"#,
    );
    assert!(is_absent(&summaries, "local", Allocate));
    assert!(is_absent(&summaries, "local", Release));
    possible(&summaries, "returned", Allocate);
}

#[test]
fn a_method_of_a_dyn_value_costs_what_its_types_do() {
    let summaries = costs(
        r#"import std.string;

trait Shape { fn name(self: Self) -> Int; }
struct Square { side: Int }
struct Round { side: Int }
impl Shape[Square] { fn name(self: Square) -> Int { self.side } }
impl Shape[Round] { fn name(self: Round) -> Int { f"{self.side}".len() } }

fn describe(shape: dyn Shape) -> Int { shape.name() }
fn both() -> Int { describe(Square { side: 1 }) + describe(Round { side: 1 }) }

fn main() -> Int { both() }
"#,
    );
    let witness = possible(&summaries, "describe", Allocate);
    let last = witness.steps.last().expect("a step");
    assert_eq!(last.source.function, "Round::name");
}

/// The frame of an `async fn` keeps the function that it waits for.
#[test]
fn an_await_costs_what_the_awaited_function_does() {
    let summaries = costs(
        r#"import std.string;

async fn count(n: Int) -> Int { n + 1 }
async fn label(n: Int) -> Int { f"{n}".len() }

async fn counts(n: Int) -> Int {
    let first = count(n);
    let second = await count(n);
    await first + second
}
async fn labels(n: Int) -> Int { await count(n) + await label(n) }

async fn main() -> Int { await counts(1) + await labels(2) }
"#,
    );
    assert!(is_absent(&summaries, "counts", Copy));
    for function in ["labels", "main"] {
        let witness = possible(&summaries, function, Copy);
        let last = witness.steps.last().expect("a step");
        assert_eq!(last.source.function, "label", "{function}");
    }
}

#[test]
fn the_example_says_which_functions_ask_for_memory() {
    let folder = Path::new("examples/core/costs_of_calls/src");
    let summaries = costs_of(&folder.join("main.aic"), ArtifactKind::Exe, false);
    let mut count = 0;
    for file in ["main.aic", "text/label.aic"] {
        let text = fs::read_to_string(folder.join(file)).expect("read the example");
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let Some(expected) = line.strip_prefix("// Asks for memory: ") else {
                continue;
            };
            let head = lines.next().expect("a function");
            let head = head.trim_start_matches("pub ").trim_start_matches("fn ");
            let function = head.split('(').next().expect("a name");
            let found = match answer(&summaries, function, Allocate) {
                Answer::Absent => "no.".to_string(),
                Answer::Possible(witness) => {
                    let last = witness.steps.last().expect("a step");
                    format!("yes, in `{}`.", last.source.function)
                }
                Answer::Unknown(reasons) => format!("{reasons:?}"),
            };
            assert_eq!(found, expected, "`{function}` in {file}");
            count += 1;
        }
    }
    assert_eq!(count, 9);
}

/// The unit is one instance of a generic function.
#[test]
fn each_instance_has_its_own_costs() {
    let summaries = costs(
        r#"fn both[T](value: T) -> (T, T) { (value, value) }
fn unused[T](value: T) -> T { value }

fn main() -> Int {
    let numbers = both(1);
    let texts = both(f"{1}");
    numbers.0
}
"#,
    );
    let instances: Vec<&str> = summaries
        .instances(|source| source.function == "both")
        .collect();
    let retains = instances
        .iter()
        .filter(|symbol| summaries.answer(symbol, Retain) != Answer::Absent);
    assert_eq!((instances.len(), retains.count()), (2, 1));
    assert_eq!(
        summaries.answer("aic_unused", Allocate),
        Answer::Unknown(BTreeMap::from([(Unknown::NoInstance, None)]))
    );
}

/// `liyana check` looks at functions that `main` does not use.
#[test]
fn a_function_that_nothing_calls_has_costs() {
    let summaries = costs(
        r#"import std.string;

fn label(n: Int) -> String { f"label {n}" }
fn size(text: String) -> Int { text.len() }

fn main() -> Int { 0 }
"#,
    );
    possible(&summaries, "label", Allocate);
    assert_eq!(
        summaries.costs(symbol(&summaries, "size")),
        Some(Costs::default())
    );
}

/// C code hands its arguments over, so an exported function releases them.
#[test]
fn an_exported_function_of_a_library_releases_its_parameter() {
    let source = "import std.string;\n\npub fn size(text: String) -> Int { text.len() }\n\n\
                  fn main() -> Int { size(\"a\") }\n";
    let package = Package::new(&[("main.aic", source)]);
    assert!(is_absent(&package.costs(), "size", Release));
    possible(
        &package.costs_for(ArtifactKind::Lib, false),
        "size",
        Release,
    );
}

#[test]
fn the_runtime_of_a_wasm_host_is_unknown() {
    let source = r#"import std.string;

fn sum(a: Int, b: Int) -> Int { a + b }
fn label(n: Int) -> Int { f"{n}".len() }

fn main() -> Int { sum(1, label(2)) }
"#;
    let summaries = Package::new(&[("main.aic", source)]).costs_for(ArtifactKind::Exe, true);
    assert!(is_absent(&summaries, "sum", Allocate));
    assert_eq!(
        unknown(&summaries, "label", Allocate),
        BTreeSet::from([Unknown::Host])
    );
}

#[test]
fn a_long_way_shows_its_start_and_its_end() {
    let count = MOST_STEPS + 10;
    let mut source = String::from("import std.string;\n\n");
    for n in 0..count {
        source.push_str(&format!("fn f{n}(x: Int) -> Int {{ f{}(x) }}\n", n + 1));
    }
    source.push_str(&format!(
        "fn f{count}(x: Int) -> Int {{ f\"{{x}}\".len() }}\n"
    ));
    source.push_str("fn main() -> Int { f0(1) }\n");
    let summaries = costs(&source);
    let witness = possible(&summaries, "f0", Allocate);
    assert_eq!(witness.steps.len(), MOST_STEPS);
    assert_eq!(witness.left_out, count + 1 - MOST_STEPS);
    assert_eq!(witness.steps[0].source.function, "f0");
    let last = witness.steps.last().expect("a step");
    assert_eq!(last.source.function, format!("f{count}"));
}

/// Everything that a call can do, by joining the calls again and again until nothing
/// changes. The second name stands for a function with every value that its parameters
/// can have.
fn joined_until_stable(trace: &Trace) -> BTreeMap<(String, bool), Costs> {
    let mut all: BTreeMap<(String, bool), Costs> = BTreeMap::new();
    for symbol in trace.functions.keys() {
        for is_whole in [false, true] {
            all.insert((symbol.clone(), is_whole), Costs::default());
        }
    }
    loop {
        let mut changed = false;
        for event in &trace.events {
            for is_whole in [false, true] {
                let mut next = Costs::default();
                next.join(&event.costs, false);
                let mut parts = vec![(&event.calls, &event.by_address)];
                let of_parameters = event.callbacks.iter().filter(|_| is_whole);
                for callback in of_parameters {
                    let part = &trace.by_target[&callback.target];
                    next.join(&part.costs, false);
                    parts.push((&part.calls, &part.by_address));
                }
                for (calls, by_address) in parts {
                    for (functions, is_whole) in [(calls, false), (by_address, true)] {
                        for function in functions {
                            next.join(&all[&(function.clone(), is_whole)], false);
                        }
                    }
                }
                let known = all.entry((event.symbol.clone(), is_whole)).or_default();
                let before = known.clone();
                known.join(&next, false);
                changed |= *known != before;
            }
        }
        if !changed {
            return all;
        }
    }
}

#[test]
fn the_search_finds_what_joining_until_stable_finds() {
    let mut files: Vec<PathBuf> = fs::read_dir("tests/cost_model/cases")
        .expect("read the cases")
        .map(|entry| entry.expect("a case").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "aic"))
        .collect();
    files.extend(
        [
            "closure_fn_values",
            "dyn_trait_objects",
            "generic_iterators",
        ]
        .map(|name| PathBuf::from(format!("examples/core/{name}.aic"))),
    );
    for file in files {
        for artifact in [ArtifactKind::Exe, ArtifactKind::Lib] {
            let summaries = costs_of(&file, artifact, false);
            let joined = joined_until_stable(summaries.trace());
            for symbol in summaries.trace().functions.keys() {
                let found = summaries.costs(symbol).expect("a function");
                let expected = &joined[&(symbol.clone(), true)];
                assert_eq!(&found, expected, "{symbol} of {}", file.display());
            }
        }
    }
}

const WORK: &str = r#"import std.env;
import std.io;
import std.option;
import std.string;
import std.vec;

struct Point { x: Int, y: Int }

fn twice(f: Fn(Int) -> Int, x: Int) -> Int { f(f(x)) }
fn length(text: String) -> Int { text.len() }
fn total(numbers: Vec[Int]) -> Int {
    let mut sum = 0;
    let mut at = 0;
    while at < numbers.len() {
        sum = sum + numbers[at];
        at = at + 1;
    }
    sum
}
fn moved(point: Point) -> Point { Point { x: point.y, y: point.x } }

fn without(n: Int, text: String, numbers: Vec[Int]) -> Int {
    let point = moved(Point { x: n, y: 1 });
    twice(|x: Int| -> Int { x % 7 + n % 3 }, n) + length(text) + total(numbers) + point.y % 5
}

fn with(n: Int) -> Int { twice(|x: Int| -> Int { f"{x}".len() + n }, n) }

fn main() -> Int effects { io, env } capabilities { io, env } {
    let text = f"text {1}";
    let numbers = [1, 2, 3];
    let count = env.arg_at(1).unwrap_or("").len();
    let is_with = env.arg_at(2).is_some();
    let mut sum = 0;
    let mut n = 0;
    while n < count {
        sum = sum + if is_with { with(n) } else { without(n, text, numbers) };
        n = n + 1;
    }
    print_int(sum % 1000);
    0
}
"#;

/// A function without `allocate` in the answer asks for no memory when it runs, with
/// and without the optimizer. One with `allocate` does.
#[test]
fn the_program_allocates_only_where_the_answer_says_so() {
    let package = Package::new(&[("main.aic", WORK)]);
    let summaries = package.costs();
    assert!(is_absent(&summaries, "without", Allocate));
    possible(&summaries, "with", Allocate);
    for level in ["-O0", "-O2"] {
        // The program counts the letters of its first argument. It looks whether there is
        // a second one.
        let allocations = |arguments: &[&str]| -> u64 {
            let output = Command::new(support::liyana())
                .args(["run", "--check-leaks", level])
                .arg(package.main())
                .arg("--")
                .args(arguments)
                .env("LIYANA_LEAK_STATS", "1")
                .output()
                .expect("run the program");
            let errors = String::from_utf8_lossy(&output.stderr).into_owned();
            let line = errors
                .lines()
                .find(|line| line.contains("\"memory_usage\""));
            let line = line.unwrap_or_else(|| panic!("no numbers in {errors}"));
            let usage: serde_json::Value = serde_json::from_str(line).expect("the numbers");
            usage["allocations"].as_u64().expect("a number")
        };
        assert_eq!(
            allocations(&["123456789"]),
            allocations(&["12345"]),
            "{level}"
        );
        let more = allocations(&["123456789", "with"]);
        assert!(more > allocations(&["12345", "with"]), "{level}");
    }
}

/// The code that the compiler writes gives the box a new cell, and no function of the
/// runtime says so.
#[test]
fn a_write_to_a_box_with_a_second_owner_is_a_detach() {
    let summaries = costs(
        r#"import std.box;
fn writes(value: Box[Int]) -> (Box[Int], Box[Int]) {
    let kept = value;
    let mut changed = value;
    *changed = 7;
    (kept, changed)
}
fn through(slot: RefMut[Box[Int]]) -> () { **slot = 1; }
fn reads(value: Box[Int]) -> Int { *value }
fn main() -> Int {
    let (kept, changed) = writes(box.new_box(1));
    let mut other = changed;
    through(&mut other);
    reads(kept) + reads(other)
}
"#,
    );
    for function in ["writes", "through"] {
        possible(&summaries, function, Operation::Detach);
        possible(&summaries, function, Operation::Allocate);
        assert!(
            is_absent(&summaries, function, Operation::Copy),
            "{function}"
        );
    }
    assert!(is_absent(&summaries, "reads", Operation::Detach));
}
