//! `liyana context --ownership` and `liyana query --ownership`: what a call of a function costs,
//! for agents. Older clients get the answers that they know.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use jsonschema::JSONSchema;
use serde_json::{json, Value};
use tempfile::TempDir;

mod support;

const EXAMPLE: &str = "examples/e7/ownership_patch";

fn aic(folder: &Path, args: &[&str]) -> Output {
    Command::new(support::liyana())
        .args(args)
        .current_dir(folder)
        .output()
        .expect("run aic")
}

fn json_of(out: &Output) -> Value {
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{error}: {text}{}", String::from_utf8_lossy(&out.stderr)))
}

/// A folder with a package of these files under `src`.
fn package(files: &[(&str, &str)]) -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let manifest = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n";
    fs::write(folder.path().join("liyana.toml"), manifest).expect("write");
    fs::create_dir(folder.path().join("src")).expect("make a folder");
    for (name, text) in files {
        fs::write(folder.path().join("src").join(name), text).expect("write");
    }
    folder
}

fn check_schema(name: &str, answer: &Value) {
    let path = format!("docs/agent-tooling/schemas/{name}.schema.json");
    let schema: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("read")).expect("JSON");
    let schema = JSONSchema::compile(&schema).expect("a schema");
    if let Err(errors) = schema.validate(answer) {
        let errors: Vec<String> = errors
            .map(|error| format!("{}: {error}", error.instance_path))
            .collect();
        panic!("not as `{name}` says: {errors:#?}\n{answer:#}");
    };
}

/// `ownership` of the answer about one function or type.
fn context(folder: &Path, target: &[&str]) -> Value {
    let args = [&["context", "--ownership", "--json", "--for"], target].concat();
    let out = aic(folder, &args);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let answer = json_of(&out);
    check_schema("context-response-1.2", &answer);
    answer["ownership"].clone()
}

fn query(folder: &Path, args: &[&str]) -> Value {
    let out = aic(folder, &[&["query", "--json"], args].concat());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    json_of(&out)
}

/// The attributes of a function and their states: `no_alloc: kept`.
fn promises(ownership: &Value) -> Vec<String> {
    let promises = ownership["promises"].as_array().expect("promises").iter();
    let text = |value: &Value| value.as_str().expect("a text").to_string();
    promises
        .map(|it| format!("{}: {}", text(&it["attribute"]), text(&it["status"])))
        .collect()
}

#[test]
fn a_client_that_does_not_ask_gets_the_answers_that_it_knows() {
    let root = Path::new(".");
    let context = |more: &[&str]| {
        let args = [
            "context",
            "--project",
            EXAMPLE,
            "--for",
            "sell_all",
            "--json",
        ];
        json_of(&aic(root, &[&args, more].concat()))
    };
    let (first, pages) = (context(&[]), context(&["--protocol", "1.1"]));
    check_schema("context-response", &first);
    check_schema("context-response-1.1", &pages);
    // The version alone adds nothing and costs nothing.
    assert_eq!(context(&["--protocol", "1.2"]), pages);

    let mut new = context(&["--ownership"]);
    check_schema("context-response-1.2", &new);
    assert_eq!(new["protocol_version"], "1.2");
    assert_eq!(context(&["--ownership", "--protocol", "1.1"]), new);
    // An old client refuses the field, so it must not get it.
    assert!(new
        .as_object_mut()
        .expect("an object")
        .remove("ownership")
        .is_some());
    new["protocol_version"] = json!("1.1");
    assert_eq!(new, pages);

    // `liyana patch` has nothing new in this version.
    let patch = |version: &str| {
        let file = format!("{EXAMPLE}/patches/later_read.json");
        let args = ["patch", "--preview", &file, "--project", EXAMPLE, "--json"];
        json_of(&aic(root, &[&args[..], &["--protocol", version]].concat()))
    };
    assert_eq!(patch("1.1")["protocol_version"], "1.1");
    assert_eq!(patch("1.2"), patch("1.1"));

    let old = query(root, &["--project", EXAMPLE]);
    check_schema("query-response", &old);
    let mut new = query(root, &["--project", EXAMPLE, "--ownership"]);
    check_schema("query-response-1.2", &new);
    let basis = json!({"model_version": "1.0", "target": "native", "profile": "program"});
    assert_eq!(new["ownership"], basis);
    assert_eq!(new["schema_version"], "1.2");
    new["schema_version"] = json!("1.0");
    new.as_object_mut().expect("an object").remove("ownership");
    for symbol in new["symbols"].as_array_mut().expect("symbols") {
        let is_function = symbol["kind"] == "function";
        let ownership = symbol
            .as_object_mut()
            .expect("a symbol")
            .remove("ownership");
        assert_eq!(ownership.is_some(), is_function);
    }
    assert_eq!(new, old);
}

#[test]
fn an_answer_says_what_it_leaves_out_and_how_to_get_it() {
    let mut body = String::new();
    for number in 0..7 {
        body += &format!("    let text{number} = f\"{{names.len()}} {number}\";\n");
        body += &format!("    let all{number} = vec.push(names, text{number});\n");
    }
    let used: Vec<String> = (0..7)
        .map(|it| format!("text{it}.len() + all{it}.len()"))
        .collect();
    let source = format!(
        "module shop;\nimport std.io;\nimport std.string;\nimport std.vec;\n\n\
         fn total(names: Vec[String]) -> Int {{\n{body}    let mut sum = {};\n    \
         for name in names {{ sum += f\"{{name}}!\".len(); }};\n    sum\n}}\n\n\
         fn main() -> Int {{ total([\"tea\"]) }}\n",
        used.join(" + ")
    );
    let folder = package(&[("main.liy", &source)]);
    let ownership = context(folder.path(), &["total"]);
    assert_eq!(ownership["status"], "known");
    let total = &ownership["instances"]["entries"][0];
    assert_eq!(total["key"], "shop::total");
    // The place in the loop comes last in the source.
    assert_eq!(total["sites"]["entries"][0]["in_loop"], true, "{total:#}");

    // The command of the answer gives the rest. It is about the same texts.
    let command = total["evidence"].as_array().expect("a command").iter();
    let command: Vec<&str> = command.map(|it| it.as_str().expect("a word")).collect();
    assert_eq!(command[0], "liyana");
    let report = json_of(&aic(folder.path(), &command[1..]));
    let program = &report["programs"][0];
    assert_eq!(program["digest"], ownership["digest"]);
    let complete = &program["functions"][0];
    for name in ["key", "possible", "unknown", "share_count"] {
        assert_eq!(complete[name], total[name], "{name}");
    }
    for name in ["sites", "shares"] {
        let all = complete[name].as_array().expect("a list");
        let shown = total[name]["entries"].as_array().expect("a list");
        assert!(all.len() > shown.len(), "{name}: {total:#}");
        assert!(shown.iter().all(|it| all.contains(it)), "{name}");
        assert_eq!(total[name]["returned"], shown.len());
        assert_eq!(total[name]["total"], all.len());
        assert_eq!(total[name]["complete"], false);
    }
    let main = context(folder.path(), &["main"]);
    assert_eq!(main["instances"]["entries"][0]["sites"]["complete"], true);

    let text = aic(folder.path(), &["context", "--for", "total", "--ownership"]);
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    let left_out = complete["sites"].as_array().expect("a list").len() - 5;
    assert!(
        text.contains(&format!("and {left_out} more places")),
        "{text}"
    );
    assert!(
        text.contains("all: liyana check . --report-ownership --function shop::total"),
        "{text}"
    );
}

#[test]
fn a_generic_function_has_an_answer_for_each_instance() {
    let folder = package(&[(
        "main.liy",
        "module shop;\nimport std.vec;\n\n\
         fn both[T](value: T) -> Vec[T] { [value, value] }\n\n\
         fn main() -> Int {\n    both(1).len() + both(true).len() + both('a').len() + \
         both(1.5).len()\n        + both(\"tea\").len() + both([1]).len()\n}\n",
    )]);
    let ownership = context(folder.path(), &["both"]);
    let instances = &ownership["instances"];
    assert_eq!(instances["total"], 6);
    assert_eq!(instances["returned"], 5);
    assert_eq!(instances["complete"], false);
    let keys: Vec<&Value> = (instances["entries"].as_array().expect("a list").iter())
        .map(|it| &it["key"])
        .collect();
    assert_eq!(keys[..2], ["shop::both[Bool]", "shop::both[Char]"]);
}

#[test]
fn equal_programs_get_equal_answers() {
    let source = fs::read_to_string(Path::new(EXAMPLE).join("src/main.liy")).expect("read");
    let folders = [(); 2].map(|()| package(&[("main.liy", &source)]));
    let answers = folders.each_ref().map(|folder| {
        let args = ["context", "--for", "sell_all", "--ownership", "--json"];
        let first = aic(folder.path(), &args).stdout;
        assert_eq!(first, aic(folder.path(), &args).stdout);
        let query = query(folder.path(), &["--ownership"]);
        let symbols = query["symbols"].as_array().expect("symbols").iter();
        let costs: Vec<Value> = symbols.map(|it| it["ownership"].clone()).collect();
        (context(folder.path(), &["sell_all"]), costs)
    });
    assert_eq!(answers[0], answers[1]);
}

#[test]
fn an_answer_says_whether_a_promise_is_kept() {
    let folder = package(&[(
        "main.liy",
        "module shop;\nimport std.vec;\n\n\
         #[no_alloc]\n#[no_share]\nfn add(left: Int, right: Int) -> Int { left + right }\n\n\
         #[no_copy]\nfn first[T](list: Vec[T]) -> Option[T] { vec.get(list, 0) }\n\n\
         fn main() -> Int { add(1, 2) }\n",
    )]);
    let add = context(folder.path(), &["add"]);
    assert_eq!(promises(&add), ["no_alloc: kept", "no_share: kept"]);
    // Nothing uses the generic function, so there is no code to check.
    let first = context(folder.path(), &["first"]);
    assert_eq!(promises(&first), ["no_copy: not_checked"]);
    assert_eq!(
        first["instances"]["entries"][0]["unknown"],
        json!(["no_instance"])
    );
    assert!(promises(&context(folder.path(), &["main"])).is_empty());

    // These programs have errors, and the answer says which promise is the cause.
    let folder = package(&[(
        "main.liy",
        "module shop;\nimport std.string;\n\n\
         #[no_alloc]\nfn title(name: String) -> String { f\"{name}!\" }\n\n\
         extern \"C\" fn hash(value: Int) -> Int effects { };\n\
         #[no_alloc]\nfn checksum(value: Int) -> Int { unsafe { hash(value) } }\n\n\
         #[no_rc]\nfn add(left: Int, right: Int) -> Int { left + right }\n\n\
         fn main() -> Int { title(\"tea\").len() + checksum(1) + add(1, 2) }\n",
    )]);
    assert_eq!(aic(folder.path(), &["check"]).status.code(), Some(1));
    let title = context(folder.path(), &["title"]);
    assert_eq!(promises(&title), ["no_alloc: broken"]);
    let possible = &title["instances"]["entries"][0]["possible"];
    assert!(possible
        .as_array()
        .expect("a list")
        .contains(&json!("allocate")));
    let checksum = context(folder.path(), &["checksum"]);
    assert_eq!(promises(&checksum), ["no_alloc: not_proven"]);
    assert_eq!(promises(&context(folder.path(), &["add"])), ["no_rc: kept"]);

    let folder = package(&[(
        "main.liy",
        "module shop;\nimport std.vec;\n\n\
         #[no_share]\n#[no_alloc]\nfn grow(list: Vec[Int]) -> Int {\n    \
         let more = vec.push(list, 1);\n    more.len() + list.len()\n}\n\n\
         fn main() -> Int { grow([1]) }\n",
    )]);
    // The check of the second owners comes first, and its error hides the other answer.
    let grow = context(folder.path(), &["grow"]);
    assert_eq!(
        promises(&grow),
        ["no_alloc: not_checked", "no_share: broken"]
    );
    let share = &grow["instances"]["entries"][0]["shares"]["entries"][0];
    assert_eq!(share["hints"][0], "move_later_use", "{grow:#}");
}

#[test]
fn an_answer_never_reads_as_free_when_nothing_is_known() {
    let folder = package(&[
        (
            "main.liy",
            "module shop.main;\nimport shop.shapes;\n\nfn wrong() -> Int { \"text\" }\n\n\
             fn main() -> Int { shapes.area(2) }\n",
        ),
        (
            "shapes.liy",
            "module shop.shapes;\n\npub struct Dot { x: Int }\n\n\
             pub trait Shape { fn size(self) -> Int; }\n\n\
             pub fn area(side: Int) -> Int { side * side }\n",
        ),
    ]);
    let status = |target: &[&str]| context(folder.path(), target)["status"].clone();
    assert_eq!(status(&["wrong"]), "program_has_errors");
    // Another file is wrong.
    assert_eq!(status(&["area"]), "known");
    assert_eq!(status(&["function", "size"]), "no_body");
    assert_eq!(status(&["struct", "Dot"]), "not_a_function");

    let answer = query(folder.path(), &["--ownership", "--kind", "function"]);
    check_schema("query-response-1.2", &answer);
    let symbols = answer["symbols"].as_array().expect("symbols").iter();
    let found: Vec<String> = symbols
        .map(|it| format!("{} {}", it["name"], it["ownership"]["status"]).replace('"', ""))
        .collect();
    let expected = [
        "area known",
        "main program_has_errors",
        "size no_body",
        "wrong program_has_errors",
    ];
    let mut sorted = found.clone();
    sorted.sort();
    assert_eq!(sorted, expected);
}

/// The last step of a slow change is often to take the attribute away, and then the build is
/// green again.
#[test]
fn a_promise_that_is_gone_is_a_breaking_change_of_a_green_program() {
    let source = |attributes: &str| {
        format!(
            "module shop;\n\n{attributes}pub fn add(left: Int, right: Int) -> Int {{\n    \
             left + right\n}}\n\nfn main() -> Int {{ add(1, 2) }}\n"
        )
    };
    let save = |folder: &TempDir| {
        let args = ["check", "--report-ownership=full", "--json"];
        let report = aic(folder.path(), &args);
        assert_eq!(report.status.code(), Some(0));
        fs::write(folder.path().join("report.json"), report.stdout).expect("write");
    };
    let old = package(&[("main.liy", &source("#[no_share]\n#[no_alloc]\n"))]);
    save(&old);
    let old_file = old.path().join("src/main.liy").display().to_string();
    let old_report = old.path().join("report.json").display().to_string();
    for (attributes, removed) in [("#[no_share]\n", "no_alloc"), ("#[no_alloc]\n", "no_share")] {
        let new = package(&[("main.liy", &source(attributes))]);
        save(&new);
        let args = [
            "diff",
            "--semantic",
            &old_file,
            "src/main.liy",
            "--fail-on-breaking",
        ];
        let diff = aic(new.path(), &args);
        assert_eq!(diff.status.code(), Some(1), "{removed}");
        let diff = json_of(&diff);
        assert_eq!(
            diff["changes"].as_array().map(Vec::len),
            Some(1),
            "{diff:#}"
        );
        assert_eq!(diff["changes"][0]["kind"], "cost_contracts_changed");
        assert_eq!(diff["changes"][0]["function"], "add");
        assert_eq!(diff["changes"][0]["detail"]["removed"], json!([removed]));
        // The costs are the same, so the other comparison has nothing to say.
        let args = ["diff", "--ownership", "--json", "--before", &old_report];
        let costs = json_of(&aic(
            new.path(),
            &[&args[..], &["--after", "report.json"]].concat(),
        ));
        assert_eq!(costs["summary"]["worse"], 0);
        assert_eq!(costs["functions"], json!([]));
    }
}

/// What an agent does that has only the fields of the answers: a patch adds a later read,
/// the comparison names its place, and the repair gives the first report again.
#[test]
fn an_agent_finds_and_repairs_a_later_read() {
    let folder = tempfile::tempdir().expect("a folder");
    let copy = folder.path();
    fs::create_dir(copy.join("src")).expect("make a folder");
    for file in ["liyana.toml", "src/main.liy"] {
        fs::copy(Path::new(EXAMPLE).join(file), copy.join(file)).expect("copy");
    }
    let patches = fs::canonicalize(Path::new(EXAMPLE).join("patches")).expect("a folder");
    let apply = |name: &str| {
        let patch = patches.join(name).display().to_string();
        let out = aic(copy, &["patch", "--apply", &patch, "--json"]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(aic(copy, &["test"]).status.code(), Some(0));
    };
    let save = |name: &str| {
        let out = aic(copy, &["check", "--report-ownership=full", "--json"]);
        fs::write(copy.join(name), &out.stdout).expect("write");
        out.stdout
    };
    let compare = |more: &[&str]| {
        let args = [
            "diff",
            "--ownership",
            "--before",
            "before.json",
            "--after",
            "after.json",
        ];
        aic(copy, &[&args, more].concat())
    };
    let first = save("before.json");

    apply("later_read.json");
    save("after.json");
    assert_eq!(compare(&["--fail-on-regression"]).status.code(), Some(1));
    let comparison = json_of(&compare(&["--json"]));
    let functions = comparison["functions"]
        .as_array()
        .expect("functions")
        .iter();
    let cause = functions
        .filter(|it| it["begins_in"] == it["key"])
        .flat_map(|it| it["changes"].as_array().expect("changes"))
        .find(|change| change["kind"] == "share_added")
        .expect("a second owner");
    let share = &cause["new"];
    assert_eq!(share["in_loop"], true);
    assert_eq!(share["hints"][0], "move_later_use");
    let source = fs::read_to_string(copy.join("src/main.liy")).expect("read");
    let line = |of: &Value| {
        let line = of["line"].as_u64().expect("a line") as usize;
        source.lines().nth(line - 1).expect("a line").trim()
    };
    assert_eq!(line(&share["at"]), "let next = sell(now, article);");
    assert_eq!(
        line(&share["later_use"]),
        "sold += audit(now[article], next[article]);"
    );
    // The answer about the function has the same place first.
    let ownership = context(copy, &["sell_all"]);
    let top = &ownership["instances"]["entries"][0];
    assert_eq!(top["shares"]["entries"][0]["at"], share["at"]);
    assert_eq!(top["sites"]["entries"][0]["key"], share["site"]);

    apply("repair.json");
    let last = save("after.json");
    assert_eq!(compare(&["--fail-on-regression"]).status.code(), Some(0));
    assert_eq!(first, last, "the report is the one before the patches");
}
