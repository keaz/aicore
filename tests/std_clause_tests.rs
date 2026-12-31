//! What `std` says about the results of its functions in C: each `ensures` clause of an
//! `intrinsic fn` is right for many arguments.
//!
//! `liyana check --show-checks` believes these clauses, because there is no code in Liyana to
//! prove them with. So the test makes a copy of `std` in which no intrinsic function has a
//! clause. A new function calls the intrinsic function and has its clauses, and a program
//! checks the clauses of such a function when it returns. The program calls each of them with
//! many arguments.
//!
//! The same program shows that a wrong clause does not stay hidden. For each comparison in
//! each clause, one more function has a mistake there, such as `<` in the place of `<=`, and
//! the program has to find it.

mod support;

#[path = "support/proofs.rs"]
mod proofs;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use proofs::{program, stdout};

const MODULES: [&str; 3] = ["vec", "string", "bytes"];
/// Calls of each function.
const CALLS: usize = 1_500;

/// A mistake that does not make its clause wrong, with the reason.
const RIGHT_ANYWAY: [(&str, &str); 3] = [
    // For one element, both `vec_len(v) - 1` and the other branch are 0.
    (
        "aic_vec_pop_intrinsic",
        "vec_len(result) == if vec_len(v) - 1 > 0 { vec_len(v) - 1 } else { 0 }",
    ),
    // `start` is -1. The part starts at 0, so it is even shorter than `end - start`.
    (
        "aic_vec_slice_intrinsic",
        "start + 1 < 0 || end < start || vec_len(result) <= end - start",
    ),
    (
        "aic_string_byte_substring_intrinsic",
        "start + 1 < 0 || end < start || string.len(result) <= end - start",
    ),
];

/// A function in C with its clauses.
struct Intrinsic {
    module: &'static str,
    name: String,
    params: Vec<(String, String)>,
    result: String,
    clauses: Vec<String>,
}

/// A length that a clause asks for, such as `vec_len(v)`, and the parameter that has it.
struct Measure {
    call: String,
    param: String,
}

/// A function in the copy of `std` that checks clauses.
struct Checked<'a> {
    intrinsic: &'a Intrinsic,
    name: String,
    clauses: Vec<String>,
    has_mistake: bool,
}

/// The declarations with clauses in `source`, and `source` without these clauses.
fn intrinsics(module: &'static str, source: &str) -> (Vec<Intrinsic>, String) {
    let mut found = Vec::new();
    let mut plain = String::new();
    let mut rest = source;
    while let Some(start) = rest.find("\nintrinsic fn ") {
        let (before, from) = rest.split_at(start + 1);
        let end = from.find(';').expect("the end of a declaration");
        let (declaration, after) = from.split_at(end);
        rest = after;
        plain += before;
        let words = declaration.split_whitespace().collect::<Vec<_>>();
        let words = words.join(" ");
        let mut parts = words.split(" ensures ");
        let head = parts.next().expect("a head");
        plain += head;
        let clauses = parts.map(str::to_string).collect::<Vec<_>>();
        if clauses.is_empty() {
            continue;
        }
        let head = head.strip_prefix("intrinsic fn ").expect("a declaration");
        let (head, result) = head.split_once(" -> ").expect("a result");
        let (name, params) = head.split_once('(').expect("parameters");
        let params = params.strip_suffix(')').expect("the end of the parameters");
        let params = params.split(", ").filter(|param| !param.is_empty());
        let params = params.map(|param| {
            let (name, ty) = param.split_once(": ").expect("a type");
            (name.to_string(), ty.to_string())
        });
        found.push(Intrinsic {
            module,
            name: name.trim_end_matches("[T]").to_string(),
            params: params.collect(),
            result: result.to_string(),
            clauses,
        });
    }
    (found, plain + rest)
}

/// Each clause once for each comparison in it, with a mistake there. All of them ask for
/// more than the clause.
fn mistakes(clause: &str) -> Vec<String> {
    let changes = [
        (" == ", " == 1 + "),
        (" <= ", " < "),
        (" >= ", " > "),
        (" < ", " + 1 < "),
        (" > ", " - 1 > "),
    ];
    let changes = changes.iter().flat_map(|(right, wrong)| {
        let places = clause.match_indices(right);
        places
            .map(move |(at, _)| format!("{}{wrong}{}", &clause[..at], &clause[at + right.len()..]))
    });
    changes.collect()
}

impl Intrinsic {
    /// The function gets the lengths of its arguments as numbers. When its clauses asked for
    /// them, the arguments would have a second owner during the call, and the function in C
    /// could never change them in place.
    fn measures(&self) -> Vec<Measure> {
        let functions = [
            "vec.vec_len",
            "vec_len",
            "string.len",
            "byte_count",
            "char_count",
        ];
        let mut found: Vec<Measure> = Vec::new();
        for (param, _) in &self.params {
            for function in functions {
                let call = format!("{function}({param})");
                let is_asked = self.clauses.iter().any(|it| it.contains(&call));
                let is_part = found
                    .iter()
                    .any(|it| it.call.ends_with(&format!(".{call}")));
                if is_asked && !is_part {
                    let param = format!("{param}_{}", function.replace('.', "_"));
                    found.push(Measure { call, param });
                }
            }
        }
        found
    }

    fn generics(&self) -> &'static str {
        match self.params.iter().any(|(_, ty)| ty.contains('T')) || self.result.contains("[T]") {
            true => "[T]",
            false => "",
        }
    }
}

impl Checked<'_> {
    fn declaration(&self) -> String {
        let intrinsic = self.intrinsic;
        let measures = intrinsic.measures();
        let own = intrinsic
            .params
            .iter()
            .map(|(name, ty)| format!("{name}: {ty}"));
        let lengths = measures.iter().map(|it| format!("{}: Int", it.param));
        let params = own.chain(lengths).collect::<Vec<_>>().join(", ");
        let clauses = self.clauses.iter().map(|clause| {
            let clause = measures.iter().fold(clause.clone(), |clause, it| {
                clause.replace(&it.call, &it.param)
            });
            format!("\n    ensures {clause}")
        });
        let args = intrinsic.params.iter().map(|(name, _)| name.as_str());
        format!(
            "\nfn {}{}({params}) -> {}{} {{\n    {}({})\n}}\n",
            self.name,
            intrinsic.generics(),
            intrinsic.result,
            clauses.collect::<String>(),
            intrinsic.name,
            args.collect::<Vec<_>>().join(", "),
        )
    }

    /// The function that calls it once, with elements of the type `element`.
    fn caller(&self, number: usize, element: &str) -> String {
        let intrinsic = self.intrinsic;
        let mut body = String::new();
        for (index, (name, ty)) in intrinsic.params.iter().enumerate() {
            let ty = ty.replace('T', element);
            let value = match (name.as_str(), ty.as_str()) {
                // So much room would need so much memory.
                ("capacity" | "additional", "Int") if !intrinsic.name.contains("try") => "small",
                // A mistake such as `at + 1 < n` must not only stop because of an overflow.
                (_, "Int") if self.has_mistake || element != "Int" => "small",
                ("value", "Int") => "element",
                (_, "Int") => "number",
                (_, "UInt8") => "byte",
                (_, "Vec[UInt8]") => "byte_list",
                (_, "Vec[Int]") => "list",
                (_, "Vec[Text]") => "text_list",
                (_, "Text") => "word",
                (_, "String") => "text",
                _ => panic!("no arguments for `{name}: {ty}` of {}", intrinsic.name),
            };
            body += &format!("    let {name} = {value}(random(seed, {index}));\n");
        }
        // In half of the calls, somebody else has the value too.
        let first = intrinsic.params.first().map_or("0", |(name, _)| name);
        body += &format!("    let other = if seed % 2 == 0 {{ Some({first}) }} else {{ None }};\n");
        for measure in intrinsic.measures() {
            let module = match measure.call.split_once('(') {
                Some((function, _)) if !function.contains('.') => format!("{}.", intrinsic.module),
                _ => String::new(),
            };
            body += &format!("    let {} = {module}{};\n", measure.param, measure.call);
        }
        let args = intrinsic.params.iter().map(|(name, _)| name.clone());
        let args = args.chain(intrinsic.measures().into_iter().map(|it| it.param));
        let ty = match intrinsic.result.contains('T') {
            true => format!(": {}", intrinsic.result.replace('T', element)),
            false => String::new(),
        };
        body += &format!(
            "    let _result{ty} = {}.{}({});\n",
            intrinsic.module,
            self.name,
            args.collect::<Vec<_>>().join(", ")
        );
        body += "    match other { Some(_) => 1, None => 0 }\n";
        format!("fn call{number}(seed: Int) -> Int {{\n{body}}}\n\n").replace("Text", "String")
    }
}

const ARGUMENTS: &str = r#"import std.bytes;
import std.io;
import std.panic;
import std.string;
import std.vec;

fn random(seed: Int, index: Int) -> Int {
    let mut mixed = (seed * 48271 + index * 69621 + 12345) % 2147483647;
    // Without the squares, two arguments of a call would depend on each other.
    for step in 0..3 {
        mixed = (mixed * mixed + seed + index * 104729 + step) % 2147483647;
    };
    mixed / 64
}

fn small(r: Int) -> Int {
    r % 9 - 2
}

fn number(r: Int) -> Int {
    match r / 9 % 16 {
        0 => 9223372036854775807,
        1 => -9223372036854775807 - 1,
        _ => small(r),
    }
}

fn element(r: Int) -> Int {
    r % 4
}

fn byte(r: Int) -> UInt8 {
    match r % 5 {
        0 => 32,
        1 => 97,
        2 => 61,
        3 => 0,
        _ => 200,
    }
}

// Some words are no UTF-8: they have a part of a character.
fn word(r: Int) -> String {
    match r % 9 {
        0 => " ",
        1 => "a",
        2 => "=",
        3 => "\u{e9}",
        4 => "\u{1f600}",
        5 => bytes.byte_substring("\u{e9}", 0, 1),
        6 => bytes.byte_substring("\u{1f600}", 1, 3),
        7 => "a=",
        _ => "",
    }
}

fn text(r: Int) -> String {
    let mut made = "";
    for i in 0..r % 5 {
        made = made + word(random(r, i));
    };
    made
}

fn list(r: Int) -> Vec[Int] {
    let mut made: Vec[Int] = [];
    for i in 0..r % 6 {
        made = made.push(element(random(r, i)));
    };
    made
}

fn text_list(r: Int) -> Vec[String] {
    let mut made: Vec[String] = [];
    for i in 0..r % 6 {
        made = made.push(word(random(r, i)));
    };
    made
}

fn byte_list(r: Int) -> Vec[UInt8] {
    let mut made: Vec[UInt8] = [];
    for i in 0..r % 6 {
        made = made.push(byte(random(r, i)));
    };
    made
}

"#;

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("make a folder");
    for entry in fs::read_dir(from).expect("read a folder") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        match entry.file_type().expect("a type").is_dir() {
            true => copy_folder(&entry.path(), &target),
            false => drop(fs::copy(entry.path(), target).expect("copy a file")),
        }
    }
}

#[test]
fn the_clauses_of_functions_in_c_are_right_and_each_mistake_is_found() {
    let std_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let mut all = Vec::new();
    let mut sources = Vec::new();
    let entries = fs::read_dir(&std_root).expect("read std");
    // The order of the folder is another one on another file system, and the program has the
    // functions in the order of the modules.
    let paths: BTreeSet<_> = entries.map(|it| it.expect("an entry").path()).collect();
    for path in paths {
        let Some(name) = path.file_name().and_then(|it| it.to_str()) else {
            continue;
        };
        let Some(name) = name.strip_suffix(".aic") else {
            continue;
        };
        let source = fs::read_to_string(&path).expect("read a module");
        match MODULES.iter().find(|module| **module == name) {
            Some(module) => {
                let (found, plain) = intrinsics(module, &source);
                assert!(!found.is_empty(), "std.{module} has no clause");
                all.extend(found);
                sources.push((*module, plain));
            }
            None => {
                let found = intrinsics("", &source).0;
                assert!(found.is_empty(), "add `{name}` to MODULES");
            }
        }
    }

    let mut checked = Vec::new();
    for intrinsic in &all {
        checked.push(Checked {
            intrinsic,
            name: format!("checked{}", checked.len()),
            clauses: intrinsic.clauses.clone(),
            has_mistake: false,
        });
        for clause in &intrinsic.clauses {
            for wrong in mistakes(clause) {
                let is_right =
                    |(name, text): &(&str, &str)| *name == intrinsic.name && *text == wrong;
                if !RIGHT_ANYWAY.iter().any(is_right) {
                    checked.push(Checked {
                        intrinsic,
                        name: format!("checked{}", checked.len()),
                        clauses: vec![wrong],
                        has_mistake: true,
                    });
                }
            }
        }
    }

    let left_out = all
        .iter()
        .flat_map(|it| &it.clauses)
        .flat_map(|it| mistakes(it));
    let left_out = left_out.count() - checked.iter().filter(|it| it.has_mistake).count();
    assert_eq!(
        left_out,
        RIGHT_ANYWAY.len(),
        "a line of RIGHT_ANYWAY is old"
    );

    let mut text = ARGUMENTS.to_string();
    let mut calls = Vec::new();
    for function in &checked {
        let is_generic = !function.intrinsic.generics().is_empty() && !function.has_mistake;
        for element in ["Int", "Text"].iter().take(1 + usize::from(is_generic)) {
            text += &function.caller(calls.len(), element);
            calls.push(function);
        }
    }
    let arms = (0..calls.len()).map(|it| format!("        {it} => call{it}(seed),\n"));
    text += &format!(
        r#"fn call(number: Int, seed: Int) -> Int {{
    match number {{
{}        _ => 0,
    }}
}}

fn main() -> Int effects {{ io, panic }} capabilities {{ io }} {{
    for number in 0..{} {{
        for seed in 0..{CALLS} {{
            match panic.catch(|| call(number, seed)) {{
                Ok(_) => (),
                Err(_) => {{
                    println_str(f"{{number}} {{seed}}");
                    break;
                }},
            }};
        }};
    }};
    println_str("end");
    0
}}
"#,
        arms.collect::<String>(),
        calls.len(),
    );

    let folder = program(&text);
    let copy = folder.path().join("std");
    copy_folder(&std_root, &copy);
    for (module, plain) in sources {
        let own = checked.iter().filter(|it| it.intrinsic.module == module);
        let source = plain + &own.map(Checked::declaration).collect::<String>();
        fs::write(copy.join(format!("{module}.aic")), source).expect("write a module");
    }
    let out = Command::new(support::liyana())
        .args(["run", "main.aic"])
        .current_dir(folder.path())
        .env("LIYANA_STD_ROOT", &copy)
        .env("LIYANA_BACKTRACE", "0")
        .output()
        .expect("run aic");
    let printed = stdout(&out);
    let errors = String::from_utf8_lossy(&out.stderr);
    let last = |text: &str| {
        let lines = text.lines().rev().take(20).collect::<Vec<_>>();
        lines.into_iter().rev().collect::<Vec<_>>().join("\n")
    };
    let is_whole = printed.ends_with("end\n");
    assert!(is_whole, "{}\n{}", last(&printed), last(&errors));

    let mut failed = BTreeSet::new();
    let mut wrong = Vec::new();
    for line in printed.lines().filter(|line| *line != "end") {
        let (number, seed) = line.split_once(' ').expect("a number and a seed");
        let number = number.parse::<usize>().expect("a number");
        failed.insert(number);
        if !calls[number].has_mistake {
            let intrinsic = calls[number].intrinsic;
            wrong.push(format!(
                "{} breaks one of its clauses (call{number}, seed {seed}): {:#?}",
                intrinsic.name, intrinsic.clauses
            ));
        }
    }
    let hidden = calls.iter().enumerate();
    let hidden = hidden.filter(|(number, it)| it.has_mistake && !failed.contains(number));
    wrong.extend(hidden.map(|(_, it)| {
        format!(
            "no call finds the mistake in `{}` of {}",
            it.clauses[0], it.intrinsic.name
        )
    }));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let mistakes = calls.iter().filter(|it| it.has_mistake).count();
    println!("{} functions, {mistakes} mistakes", all.len());
}

/// The proofs know one fact about texts that is no clause: there are at most as many
/// characters as bytes. A byte that is no UTF-8 is one character.
#[test]
fn a_text_has_at_most_as_many_characters_as_bytes() {
    let text = format!(
        r#"import std.char;
{ARGUMENTS}fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let mut wrong = 0;
    let mut broken = 0;
    let mut full = 0;
    let mut fewer = 0;
    for seed in 0..{CALLS} {{
        let s = text(random(seed, 0));
        let count = char.chars(s).len();
        if count > s.len() || count != string.char_count(s) {{
            wrong += 1;
        }};
        if !string.is_valid_utf8(string.string_to_bytes(s)) {{
            broken += 1;
        }};
        if count == s.len() {{
            full += 1;
        }} else {{
            fewer += 1;
        }};
    }};
    println_str(f"{{wrong}} {{broken > 100}} {{full > 100}} {{fewer > 100}}");
    0
}}
"#
    );
    let folder = program(&text);
    let out = proofs::aic(&folder, &["run", "main.aic"], None);
    let errors = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stdout(&out), "0 true true true\n", "{errors}");
}

/// People read about the public function, so `liyana doc` shows there what `std` says about the
/// function in C.
#[test]
fn aic_doc_shows_the_clauses_at_the_public_function() {
    let folder = program(
        "import std.bytes;\nimport std.vec;\n\nfn main() -> Int {\n    vec.vec_of(1).len()\n}\n",
    );
    let args = ["doc", "main.aic", "--format", "json", "-o", "api"];
    let out = proofs::aic(&folder, &args, None);
    assert!(out.status.success(), "{}", stdout(&out));
    let docs = fs::read_to_string(folder.path().join("api/api.json")).expect("the documentation");
    let docs: serde_json::Value = serde_json::from_str(&docs).expect("JSON");
    let ensures = |module: &str, name: &str| {
        let modules = docs["modules"].as_array().expect("modules");
        let items = modules.iter().find(|it| it["module"] == module);
        let items = items.and_then(|it| it["items"].as_array()).expect("items");
        let item = items.iter().find(|it| it["name"] == name).expect(name);
        item["ensures"].as_str().expect("a clause").to_string()
    };
    let more = "(vec_len(result) == (vec_len(v) + 1))";
    assert_eq!(ensures("std.vec", "push"), more);
    assert_eq!(ensures("std.vec", "aic_vec_push_intrinsic"), more);
    assert_eq!(
        ensures("std.vec", "first"),
        "match result { Some(_) => (vec_len(v) > 0), None => (vec_len(v) == 0) }"
    );
    // The names of the parameters are those of the public function.
    assert_eq!(
        ensures("std.bytes", "to_byte_values"),
        "(vec.vec_len(result) == string.len(data.data))"
    );
}
