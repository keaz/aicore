//! The corpus of the port (#661): a test that compiles a new source makes
//! `make port-corpus-check` fail until the corpus is updated.
//!
//! The tests here work with a corpus that has only the files of the repository. The tests of
//! `scripts/port/corpus_tests.py` look at the parts of the tool.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use support::library::driver::{run_frontend, run_frontend_with_sources};
use tempfile::{tempdir, TempDir};

mod support;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

/// A source that only the test below compiles, so it is not in the corpus.
const NEW_SOURCE: &str = "fn main() -> Int { a_name_that_no_other_program_has }\n";

struct Project {
    folder: TempDir,
}

impl Project {
    fn new() -> Self {
        let folder = tempdir().expect("a folder");
        let project = Project { folder };
        let output = project.tool(&["update", "--from-records"]);
        assert!(output.status.success(), "{}", text(&output));
        project
    }

    fn records(&self) -> PathBuf {
        self.folder.path().join("records")
    }

    /// Runs one of the ignored tests below as `make` does.
    fn run_test(&self, name: &str) {
        let output = Command::new(std::env::current_exe().expect("this program"))
            .args(["--ignored", "--exact", name])
            .env(support::corpus::VARIABLE, self.records())
            .output()
            .expect("run a test");
        assert!(output.status.success(), "{}", text(&output));
        assert!(text(&output).contains("1 passed"), "{}", text(&output));
    }

    fn tool(&self, arguments: &[&str]) -> Output {
        Command::new("python3")
            .arg(Path::new(ROOT).join("scripts/port/corpus.py"))
            .arg("--corpus")
            .arg(self.folder.path().join("corpus"))
            .arg("--records")
            .arg(self.records())
            .args(arguments)
            .output()
            .expect("run corpus.py")
    }

    fn index(&self) -> serde_json::Value {
        let index = fs::read_to_string(self.folder.path().join("corpus/corpus.json"));
        serde_json::from_str(&index.expect("read the index")).expect("JSON")
    }

    /// The commands of the entries that the test `name` of this file uses.
    fn commands_of(&self, name: &str) -> Vec<(String, serde_json::Value)> {
        let index = self.index();
        let entries = index.as_object().expect("an object").iter();
        let used = entries.filter_map(|(_, entry)| {
            let commands = &entry["used"]["tests/port_corpus_tests.rs"][name];
            let kind = entry["kind"].as_str()?.to_string();
            (!commands.is_null()).then(|| (kind, commands.clone()))
        });
        used.collect()
    }
}

fn text(output: &Output) -> String {
    let texts = [&output.stdout, &output.stderr];
    texts.map(|text| String::from_utf8_lossy(text)).concat()
}

fn write(folder: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().expect("a folder")).expect("make a folder");
        fs::write(path, text).expect("write a file");
    }
}

#[test]
fn a_repository_in_a_temporary_folder_has_its_own_files() {
    let folder = tempdir().expect("a folder");
    let folder = fs::canonicalize(folder.path()).expect("the path without links");
    let repository = folder.join("repository");
    let caller = support::corpus::Caller {
        folder: folder.join("records"),
        program: folder.join("program"),
        file: String::new(),
        test: String::new(),
        temporary: vec![folder.clone(), repository.join("work")],
        repository,
    };
    for (path, expected) in [
        ("repository/std/new.liy", Some("std/new.liy")),
        ("repository/work/.tmpA/main.liy", None),
        ("repository/target/main.liy", None),
        (".tmpA/main.liy", None),
    ] {
        let found = caller.in_repository(&folder.join(path));
        assert_eq!(found.as_deref(), expected.map(Path::new), "{path}");
    }
}

#[test]
#[ignore = "another test starts it"]
fn compiles_a_new_source() {
    let folder = tempdir().expect("a folder");
    write(folder.path(), &[("wrong.liy", NEW_SOURCE)]);
    let found = run_frontend(&folder.path().join("wrong.liy")).expect("check");
    assert!(liyana::driver::has_errors(&found.diagnostics));
    let executable = support::liyana();
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        // The recorder of a test and a copy made for another folder must each have
        // just one path, even while the cached recorder is still on disk.
        let copy = folder.path().join("liyana");
        support::copy_compiler(Path::new(executable), &copy);
        for path in [Path::new(executable), copy.as_path()] {
            let file = fs::metadata(path).expect("the recorder");
            assert_eq!(file.nlink(), 1, "shared recorder at {}", path.display());
        }
    }
    let output = Command::new(executable)
        .args(["check", "wrong.liy", "--json"])
        .current_dir(folder.path())
        .output()
        .expect("run aic");
    assert_eq!(output.status.code(), Some(1));
}

#[test]
#[ignore = "another test starts it"]
fn compiles_packages() {
    let folder = tempdir().expect("a folder");
    let path = folder.path().display();
    let source = format!(
        "import tools.text;\nfn main() -> Int {{ let path = \"{path}/data\"; text.size(path) }}\n"
    );
    write(
        folder.path(),
        &[
            (
                "app/liyana.toml",
                "[package]\nname = \"app\"\n\n[dependencies]\ntools = { path = \"../tools\" }\n",
            ),
            ("app/src/main.liy", &source),
            ("app/notes.txt", "no source\n"),
            ("tools/liyana.toml", "[package]\nname = \"tools\"\n"),
            (
                "tools/src/text.liy",
                "module tools.text;\npub fn size(text: String) -> Int { 7 }\n",
            ),
        ],
    );
    let output = Command::new(support::liyana())
        .arg("check")
        .current_dir(folder.path().join("app"))
        .output()
        .expect("run aic");
    assert!(output.status.success(), "{}", text(&output));
}

#[test]
#[ignore = "another test starts it"]
fn asks_a_daemon() {
    let folder = tempdir().expect("a folder");
    let source = "fn main() -> Int { a_name_that_only_the_daemon_gets }\n";
    write(folder.path(), &[("main.liy", source)]);
    let mut daemon = Command::new(support::liyana())
        .arg("daemon")
        .current_dir(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the daemon");
    let messages = concat!(
        r#"{"jsonrpc": "2.0", "id": 1, "method": "check", "params": {"input": "main.liy"}}"#,
        "\n",
        r#"{"jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": {}}"#,
        "\n"
    );
    let mut stdin = daemon.stdin.take().expect("stdin");
    std::io::Write::write_all(&mut stdin, messages.as_bytes()).expect("ask");
    let output = daemon.wait_with_output().expect("the end of the daemon");
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("E1208"), "{}", text(&output));
}

/// The project of an editor, and its messages for `liyana lsp`: two files are opened directly after
/// each other, one of them changes, and both are closed.
fn project_and_messages(folder: &Path) -> Vec<Vec<u8>> {
    let main = "import app.new;\nfn main() -> Int { 0 }\n";
    write(
        folder,
        &[
            ("liyana.toml", "[package]\nname = \"app\"\n"),
            ("src/main.liy", main),
        ],
    );
    let uri = |name: &str| format!("file://{}/src/{name}", folder.display());
    let document = |name: &str, text: &str| {
        let document = serde_json::json!({"uri": uri(name), "text": text, "version": 1});
        serde_json::json!({ "textDocument": document })
    };
    let place = |name: &str| {
        serde_json::json!({
            "textDocument": {"uri": uri(name)},
            "position": {"line": 0, "character": 0}
        })
    };
    let change = serde_json::json!({
        "textDocument": {"uri": uri("new.liy"), "version": 2},
        "contentChanges": [{"text": "wrong"}, {"text": NEW_TEXTS[1]}]
    });
    let messages = [
        ("textDocument/didOpen", document("main.liy", MAIN_TEXT)),
        ("textDocument/didOpen", document("new.liy", NEW_TEXTS[0])),
        ("textDocument/didChange", change),
        ("textDocument/hover", place("main.liy")),
        ("textDocument/didClose", place("main.liy")),
        ("textDocument/didClose", place("new.liy")),
        ("shutdown", serde_json::Value::Null),
        // The server has ended.
        ("textDocument/didOpen", document("main.liy", "too late")),
    ];
    let messages = messages.into_iter().enumerate();
    let texts = messages.map(|(id, (method, params))| {
        let message = serde_json::json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params
        });
        let message = message.to_string();
        format!("Content-Length: {}\r\n\r\n{message}", message.len()).into_bytes()
    });
    texts.collect()
}

const MAIN_TEXT: &str = "import app.new;\n// \u{e4} } \u{1f600}\nfn main() -> Int { 1 }\n";
const NEW_TEXTS: [&str; 2] = [
    "module app.new;\n",
    "module app.new;\nfn a() -> Int { 1 }\n",
];

/// The same bytes in one piece, message by message, byte by byte, and with borders inside of
/// the messages.
fn in_pieces(messages: &[Vec<u8>]) -> Vec<Vec<Vec<u8>>> {
    let all = messages.concat();
    let of = |size: usize| all.chunks(size).map(<[u8]>::to_vec).collect::<Vec<_>>();
    vec![vec![all.clone()], messages.to_vec(), of(1), of(97)]
}

/// Gives the pieces to a process of `liyana <command>`. The records of each message, as names and
/// texts of files, and all bytes for the process.
fn states(folder: &Path, command: &str, pieces: &[Vec<u8>]) -> (Vec<Vec<String>>, Vec<u8>) {
    let records = tempdir().expect("a folder");
    let caller = support::corpus::Caller {
        folder: records.path().to_path_buf(),
        program: PathBuf::new(),
        file: String::new(),
        test: String::new(),
        repository: PathBuf::from(ROOT),
        temporary: vec![std::env::temp_dir()],
    };
    let mut known = Vec::new();
    // What is new since the last call.
    let mut new = || {
        let files = fs::read_dir(records.path().join("records"));
        let files = files.into_iter().flatten().map(|it| it.expect("a file"));
        for file in files.map(|it| it.path()) {
            if known.iter().any(|(path, _)| *path == file) {
                continue;
            }
            let fields = support::corpus::decode(&fs::read(&file).expect("a record"));
            let fields = fields.into_iter().filter(|(name, _)| name != "folder");
            let texts = fields.map(|(name, value)| {
                let value = String::from_utf8(value).expect("UTF-8");
                format!("{name}: {value}")
            });
            known.push((file, texts.collect::<Vec<_>>()));
        }
        known.iter().map(|(_, texts)| texts.clone()).collect()
    };
    let arguments = [command.to_string()];
    let conversation = support::corpus::Conversation::new(caller, folder, &arguments);
    let mut conversation = conversation.expect("a command with messages");
    let mut states: Vec<Vec<String>> = Vec::new();
    let mut given = Vec::new();
    for piece in pieces {
        conversation.add(piece);
        while let Some(message) = conversation.next_message() {
            given.extend(message);
            // The process has only now this message, and the record is there.
            states = new();
        }
    }
    given.extend(conversation.rest());
    if !given.is_empty() {
        states = new();
    }
    (states, given)
}

#[test]
fn the_records_of_messages_do_not_depend_on_the_pieces() {
    let folder = tempdir().expect("a folder");
    let folder = folder.path().canonicalize().expect("the path");
    let messages = project_and_messages(&folder);
    let on_disk = fs::read_to_string(folder.join("src/main.liy")).expect("a file");
    // `main.liy` and `new.liy` after each message that changes something. A request has the
    // state of the message before it.
    let expected = [
        (MAIN_TEXT, None),
        (MAIN_TEXT, Some(NEW_TEXTS[0])),
        (MAIN_TEXT, Some(NEW_TEXTS[1])),
        (&on_disk, Some(NEW_TEXTS[1])),
        (&on_disk, None),
    ];
    for pieces in in_pieces(&messages) {
        let (states, given) = states(&folder, "lsp", &pieces);
        assert_eq!(given, messages.concat());
        assert_eq!(states.len(), expected.len(), "{states:#?}");
        for (state, (main, new)) in states.iter().zip(expected) {
            let mut files = vec!["name: src/main.liy".to_string(), format!("text: {main}")];
            files.extend(new.map(|_| "name: src/new.liy".to_string()));
            files.extend(new.map(|text| format!("text: {text}")));
            assert!(state.ends_with(&files), "{state:#?}\n{files:#?}");
        }
    }

    // Lines for a daemon. The last one has no end, and the daemon takes it.
    let folder = tempdir().expect("a folder");
    let folder = folder.path();
    write(
        folder,
        &[("a.liy", "fn a() -> Int { 1 }\n"), ("b.liy", "fn b() {}\n")],
    );
    let ask =
        |file: &str| format!(r#"{{"id": 1, "method": "check", "params": {{"input": "{file}"}}}}"#);
    let messages = [ask("a.liy") + "\n", "\n".to_string(), ask("b.liy")];
    let messages = messages.map(String::into_bytes);
    for pieces in in_pieces(&messages) {
        let (states, given) = states(folder, "daemon", &pieces);
        assert_eq!(given, messages.concat());
        let files: Vec<_> = states.iter().map(|it| it.last().expect("a text")).collect();
        assert_eq!(files, ["text: fn a() -> Int { 1 }\n", "text: fn b() {}\n"]);
    }
}

#[test]
fn a_message_without_a_length_does_not_wait() {
    let lines = b"Content-Type: x\r\n\r\n{}".to_vec();
    let folder = tempdir().expect("a folder");
    let (states, given) = states(folder.path(), "lsp", &[lines.clone()]);
    assert!(states.is_empty());
    assert_eq!(given, lines);
}

#[test]
#[ignore = "another test starts it"]
fn opens_two_files_in_an_editor() {
    let folder = tempdir().expect("a folder");
    let folder = folder.path().canonicalize().expect("the path");
    let messages = project_and_messages(&folder);
    for pieces in in_pieces(&messages[..7]) {
        let mut server = Command::new(support::liyana())
            .arg("lsp")
            .current_dir(&folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the server");
        let mut stdin = server.stdin.take().expect("stdin");
        for piece in pieces {
            std::io::Write::write_all(&mut stdin, &piece).expect("ask");
        }
        let output = server.wait_with_output().expect("the end of the server");
        assert!(output.status.success(), "{}", text(&output));
        // The answer for `shutdown`.
        assert!(text(&output).contains(r#""id":6"#), "{}", text(&output));
    }
}

#[test]
fn an_entry_for_each_state_of_the_files_in_an_editor() {
    let project = Project::new();
    project.run_test("opens_two_files_in_an_editor");
    let output = project.tool(&["update", "--from-records"]);
    assert!(output.status.success(), "{}", text(&output));
    let found = project.commands_of("opens_two_files_in_an_editor");
    let command = serde_json::json!([{"in": ".", "run": ["lsp"]}]);
    assert_eq!(found, vec![("package".to_string(), command); 5]);
}

#[test]
#[ignore = "another test starts it"]
fn has_files_that_only_an_editor_has() {
    let folder = tempdir().expect("a folder");
    let folder = folder
        .path()
        .canonicalize()
        .expect("the path of the folder");
    let main = "import app.more;\nimport std.only_here;\nfn main() -> Int { 0 }\n";
    write(
        &folder,
        &[
            ("liyana.toml", "[package]\nname = \"app\"\n"),
            ("src/main.liy", main),
        ],
    );
    let std = Path::new(ROOT).canonicalize().expect("the repository");
    let texts = [
        (folder.join("src/more.liy"), "module app.more;\n"),
        (std.join("std/only_here.liy"), "module std.only_here;\n"),
    ];
    let texts = texts.map(|(path, text)| (path, text.to_string()));
    let main = folder.join("src/main.liy");
    let found = run_frontend_with_sources(&main, Default::default(), &texts.into());
    let found = found.expect("check").diagnostics;
    assert!(!liyana::driver::has_errors(&found), "{found:#?}");
}

#[test]
fn a_test_with_a_new_wrong_program_needs_an_update_of_the_corpus() {
    let project = Project::new();
    project.run_test("compiles_a_new_source");
    let output = project.tool(&["check"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    for part in [
        "tests/port_corpus_tests.rs: these tests compile a source that is not in the corpus:",
        "    compiles_a_new_source\n",
        "    make port-corpus TEST=port_corpus_tests\n",
    ] {
        assert!(text(&output).contains(part), "{part}: {}", text(&output));
    }
    // A second look at the same records finds the same.
    assert_eq!(project.tool(&["check"]).status.code(), Some(1));

    let output = project.tool(&["update", "--from-records"]);
    assert!(output.status.success(), "{}", text(&output));
    let output = project.tool(&["check"]);
    assert!(output.status.success(), "{}", text(&output));
    let expected = serde_json::json!([
        {"call": "driver::run_frontend"},
        {"run": ["check", "{file}", "--json"]},
    ]);
    assert_eq!(
        project.commands_of("compiles_a_new_source"),
        [("file".to_string(), expected)]
    );

    // Nothing ran since the last check, so a green answer would say nothing.
    let output = project.tool(&["check"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("there is nothing in"));
}

#[test]
fn an_entry_has_the_packages_and_no_path_of_this_computer() {
    let project = Project::new();
    project.run_test("compiles_packages");
    let output = project.tool(&["update", "--from-records"]);
    assert!(output.status.success(), "{}", text(&output));
    let expected = serde_json::json!([{"in": "app", "run": ["check"]}]);
    assert_eq!(
        project.commands_of("compiles_packages"),
        [("package".to_string(), expected)]
    );
    let files = project.folder.path().join("files");
    let output = project.tool(&["extract", files.to_str().expect("a UTF-8 path")]);
    assert!(output.status.success(), "{}", text(&output));
    let folders = fs::read_dir(&files).expect("the entries");
    let mut folders = folders.map(|it| it.expect("an entry").path());
    let of_test = folders.find(|it| {
        let main = fs::read_to_string(it.join("app/src/main.liy")).unwrap_or_default();
        main.contains("let path = \"/entry/data\"")
    });
    let of_test = of_test.expect("the entry of the test");
    assert!(of_test.join("app/liyana.toml").exists());
    assert!(of_test.join("tools/liyana.toml").exists());
    assert!(of_test.join("tools/src/text.liy").exists());
    assert!(!of_test.join("app/notes.txt").exists());
}

#[test]
fn files_that_only_an_editor_has_are_inputs() {
    let project = Project::new();
    project.run_test("has_files_that_only_an_editor_has");
    let output = project.tool(&["update", "--from-records"]);
    assert!(output.status.success(), "{}", text(&output));
    let call = "driver::run_frontend_with_sources";
    let mut found = project.commands_of("has_files_that_only_an_editor_has");
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        found,
        [
            (
                "file".to_string(),
                serde_json::json!([{"call": call, "of": "std/only_here.liy"}])
            ),
            (
                "package".to_string(),
                serde_json::json!([{"call": call, "of": "{entry}/src/main.liy"}])
            ),
        ]
    );
    let files = project.folder.path().join("files");
    let output = project.tool(&["extract", files.to_str().expect("a UTF-8 path")]);
    assert!(output.status.success(), "{}", text(&output));
    let folders = fs::read_dir(&files).expect("the entries");
    let mut folders = folders.map(|it| it.expect("an entry").path());
    let more = "module app.more;\n";
    assert!(
        folders.any(|it| fs::read(it.join("src/more.liy")).is_ok_and(|it| it == more.as_bytes()))
    );
}

#[test]
fn the_messages_for_a_daemon_have_sources_too() {
    let project = Project::new();
    project.run_test("asks_a_daemon");
    let output = project.tool(&["check"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("    asks_a_daemon\n"));
}
