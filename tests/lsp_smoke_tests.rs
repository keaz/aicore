use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tempfile::tempdir;

mod support;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn file_uri(path: &Path) -> String {
    format!("file://{}", path.to_string_lossy())
}

fn send_message(writer: &mut dyn Write, message: &Value) {
    let body = serde_json::to_string(message).expect("serialize message");
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body).expect("write frame");
    writer.flush().expect("flush frame");
}

fn read_message(reader: &mut dyn BufRead) -> Value {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read header line");
        assert!(n > 0, "unexpected EOF while reading LSP header");
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some(value) = trimmed.strip_prefix("Content-Length:") {
            content_length = Some(value.trim().parse::<usize>().expect("parse content length"));
        }
    }

    let len = content_length.expect("missing Content-Length");
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).expect("read body");
    serde_json::from_slice(&body).expect("parse json")
}

#[test]
fn lsp_hover_definition_and_formatting_smoke() {
    let repo = repo_root();
    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(&repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "rootUri": file_uri(&repo),
                "capabilities": {}
            }
        }),
    );
    let init = read_message(&mut stdout);
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["capabilities"]["hoverProvider"], true);
    assert_eq!(init["result"]["capabilities"]["definitionProvider"], true);
    assert_eq!(
        init["result"]["capabilities"]["documentFormattingProvider"],
        true
    );
    assert!(init["result"]["capabilities"]["completionProvider"].is_object());
    assert_eq!(init["result"]["capabilities"]["renameProvider"], true);
    assert_eq!(init["result"]["capabilities"]["codeActionProvider"], true);
    assert_eq!(
        init["result"]["capabilities"]["semanticTokensProvider"]["full"],
        true
    );

    let file = repo.join("examples/e7/lsp_project/src/main.liy");
    let uri = file_uri(&file);
    let text = fs::read_to_string(&file).expect("read source");

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": uri,
                    "languageId": "aic",
                    "version": 1,
                    "text": text
                }
            }
        }),
    );

    let publish = read_message(&mut stdout);
    assert_eq!(publish["method"], "textDocument/publishDiagnostics");
    assert!(publish["params"]["diagnostics"].as_array().is_some());

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/hover",
            "params": {
                "textDocument": {"uri": uri},
                "position": {"line": 4, "character": 3}
            }
        }),
    );
    let hover = read_message(&mut stdout);
    assert_eq!(hover["id"], 2);
    let hover_value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_default();
    assert!(hover_value.contains("fn add"), "hover={hover:#}");

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/definition",
            "params": {
                "textDocument": {"uri": uri},
                "position": {"line": 4, "character": 3}
            }
        }),
    );
    let definition = read_message(&mut stdout);
    assert_eq!(definition["id"], 3);
    let def_uri = definition["result"]["uri"].as_str().unwrap_or_default();
    assert!(
        def_uri.ends_with("examples/e7/lsp_project/src/math.liy"),
        "definition={definition:#}"
    );

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "textDocument/formatting",
            "params": {
                "textDocument": {"uri": uri},
                "options": {"tabSize": 2, "insertSpaces": true}
            }
        }),
    );
    let formatting = read_message(&mut stdout);
    assert_eq!(formatting["id"], 4);
    assert!(formatting["result"].is_array());

    let completion_start = Instant::now();
    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "textDocument/completion",
            "params": {
                "textDocument": {"uri": uri},
                "position": {"line": 4, "character": 3}
            }
        }),
    );
    let completion = read_message(&mut stdout);
    assert_eq!(completion["id"], 6);
    let completion_items = completion["result"].as_array().expect("completion array");
    assert!(
        completion_items.iter().any(|item| item["label"] == "add"),
        "completion={completion:#}"
    );
    assert!(
        completion_start.elapsed() <= Duration::from_millis(750),
        "completion latency too high: {:?}",
        completion_start.elapsed()
    );

    let rename_start = Instant::now();
    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "textDocument/rename",
            "params": {
                "textDocument": {"uri": uri},
                "position": {"line": 4, "character": 3},
                "newName": "sum"
            }
        }),
    );
    let rename = read_message(&mut stdout);
    assert_eq!(rename["id"], 7);
    let changes = rename["result"]["changes"]
        .as_object()
        .expect("rename changes");
    let has_main = changes
        .keys()
        .any(|k| k.ends_with("examples/e7/lsp_project/src/main.liy"));
    let has_math = changes
        .keys()
        .any(|k| k.ends_with("examples/e7/lsp_project/src/math.liy"));
    assert!(has_main && has_math, "rename={rename:#}");
    assert!(
        rename_start.elapsed() <= Duration::from_millis(750),
        "rename latency too high: {:?}",
        rename_start.elapsed()
    );

    let semantic_start = Instant::now();
    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "textDocument/semanticTokens/full",
            "params": {
                "textDocument": {"uri": uri}
            }
        }),
    );
    let semantic = read_message(&mut stdout);
    assert_eq!(semantic["id"], 8);
    assert!(semantic["result"]["data"].as_array().is_some());
    assert!(
        !semantic["result"]["data"]
            .as_array()
            .expect("token array")
            .is_empty(),
        "semantic={semantic:#}"
    );
    assert!(
        semantic_start.elapsed() <= Duration::from_millis(750),
        "semantic token latency too high: {:?}",
        semantic_start.elapsed()
    );

    let fix_dir = tempdir().expect("tempdir");
    let fix_file = fix_dir.path().join("fixable.liy");
    let fix_uri = file_uri(&fix_file);
    let fix_source = "module fix.main;\nfn main() -> Int {\n  let x = 1\n  x\n}\n";
    fs::write(&fix_file, fix_source).expect("write fix source");
    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": fix_uri,
                    "languageId": "aic",
                    "version": 1,
                    "text": fix_source
                }
            }
        }),
    );
    let _fix_publish = read_message(&mut stdout);

    let action_start = Instant::now();
    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "textDocument/codeAction",
            "params": {
                "textDocument": {"uri": fix_uri},
                "range": {
                    "start": {"line": 2, "character": 2},
                    "end": {"line": 2, "character": 12}
                },
                "context": { "diagnostics": [] }
            }
        }),
    );
    let actions = read_message(&mut stdout);
    assert_eq!(actions["id"], 9);
    let action_items = actions["result"].as_array().expect("action array");
    assert!(!action_items.is_empty(), "actions={actions:#}");
    assert_eq!(action_items[0]["kind"], "quickfix");
    assert!(
        action_start.elapsed() <= Duration::from_millis(750),
        "code action latency too high: {:?}",
        action_start.elapsed()
    );

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "shutdown",
            "params": null
        }),
    );
    let shutdown = read_message(&mut stdout);
    assert_eq!(shutdown["id"], 5);

    drop(stdin);
    let status = child.wait().expect("wait lsp");
    assert!(status.success(), "status={status:?}");
}

#[test]
fn lsp_formatting_keeps_comments_and_typed_holes() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    let text = "// keep me\nfn plus_one(x: _) -> _ { x + 1 }\n\nfn main() -> Int {\n    plus_one(1) // call\n}\n";
    fs::write(&file, text).expect("write source");
    let uri = file_uri(&file);

    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"rootUri": file_uri(dir.path()), "capabilities": {}}
        }),
    );
    assert_eq!(read_message(&mut stdout)["id"], 1);

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {"uri": uri, "languageId": "aic", "version": 1, "text": text}
            }
        }),
    );
    let publish = read_message(&mut stdout);
    assert_eq!(publish["method"], "textDocument/publishDiagnostics");

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/formatting",
            "params": {
                "textDocument": {"uri": uri},
                "options": {"tabSize": 4, "insertSpaces": true}
            }
        }),
    );
    let formatting = read_message(&mut stdout);
    assert_eq!(formatting["id"], 2);
    let edits = formatting["result"].as_array().expect("edit array");
    assert_eq!(edits.len(), 1, "formatting={formatting:#}");
    assert_eq!(
        edits[0]["newText"],
        "// keep me\nfn plus_one(x: _) -> _ {\n    x + 1\n}\n\nfn main() -> Int {\n    plus_one(1) // call\n}\n"
    );

    send_message(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null}),
    );
    assert_eq!(read_message(&mut stdout)["id"], 3);
    drop(stdin);
    let status = child.wait().expect("wait lsp");
    assert!(status.success(), "status={status:?}");
}

#[test]
fn lsp_diagnostics_codes_match_cli_check() {
    let repo = repo_root();

    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(&repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"rootUri": file_uri(&repo), "capabilities": {}}
        }),
    );
    let _ = read_message(&mut stdout);

    let codes = |found: &Value| {
        let found = found.as_array().expect("diagnostics array").iter();
        let codes = found.filter_map(|it| it.get("code").and_then(Value::as_str));
        codes.map(ToString::to_string).collect::<BTreeSet<_>>()
    };
    // The second file has no errors, but a variable that nothing reads.
    for (name, status) in [("diag_errors.liy", 1), ("unused_warnings.liy", 0)] {
        let file = repo.join("examples/e7").join(name);
        let text = fs::read_to_string(&file).expect("read source");
        send_message(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": file_uri(&file),
                        "languageId": "aic",
                        "version": 1,
                        "text": text
                    }
                }
            }),
        );
        let publish = read_message(&mut stdout);
        let lsp_codes = codes(&publish["params"]["diagnostics"]);

        let cli = Command::new(support::liyana())
            .arg("check")
            .arg(&file)
            .arg("--json")
            .current_dir(&repo)
            .output()
            .expect("run cli check");
        assert_eq!(cli.status.code(), Some(status));
        let cli_json: Value = serde_json::from_slice(&cli.stdout).expect("cli json");
        assert_eq!(lsp_codes, codes(&cli_json), "{name}");
        assert!(status == 1 || lsp_codes.contains("E6006"), "{lsp_codes:?}");
    }

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "shutdown",
            "params": null
        }),
    );
    let _ = read_message(&mut stdout);

    drop(stdin);
    let status = child.wait().expect("wait lsp");
    assert!(status.success(), "status={status:?}");
}

#[test]
fn lsp_hover_shows_which_parameters_a_function_takes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    let text = "import std.map;\nfn finish(m: Map[String, Int]) -> Int { map.close_map(m); 0 }\nfn count(m: Map[String, Int]) -> Int { map.size(m) }\nfn main() -> Int { 0 }\n";
    fs::write(&file, text).expect("write source");
    let uri = file_uri(&file);

    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(dir.path())
        .env("LIYANA_STD_ROOT", repo_root().join("std"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"rootUri": file_uri(dir.path()), "capabilities": {}}
        }),
    );
    let _ = read_message(&mut stdout);
    send_message(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {"uri": uri, "languageId": "aic", "version": 1, "text": text}
            }
        }),
    );
    let _ = read_message(&mut stdout);

    for (id, line, expected) in [(2, 1, "`m` takes:"), (3, 2, "`m` borrows:")] {
        send_message(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": {"uri": uri},
                    "position": {"line": line, "character": 4}
                }
            }),
        );
        let hover = read_message(&mut stdout);
        assert_eq!(hover["id"], id);
        let value = hover["result"]["contents"]["value"]
            .as_str()
            .unwrap_or_default();
        assert!(value.contains(expected), "hover={hover:#}");
    }

    send_message(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": 9, "method": "shutdown", "params": null}),
    );
    let _ = read_message(&mut stdout);
    send_message(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "method": "exit", "params": null}),
    );
    drop(stdin);
    assert!(child.wait().expect("lsp exit").success());
}

/// Two modules declare a type, a function and a method with the same names. Each
/// answer has to name the right one of them.
#[test]
fn lsp_keeps_equal_names_of_two_modules_apart() {
    let dir = tempdir().expect("tempdir");
    let project = dir.path().join("my projects");
    let source = project.join("src");
    let file_uri = |path: &Path| file_uri(path).replace(' ', "%20");
    let util = |module: &str| {
        format!(
            "module {module}.util;\npub struct Id {{ pub n: Int }}\n\
             impl Id {{ pub fn half(self) -> Int {{ self.n / 2 }} }}\n\
             pub fn make(n: Int) -> Id {{ Id {{ n: n }} }}\n"
        )
    };
    let main = "module app.main;\nimport a.util;\nimport b.util;\nfn main() -> Int {\n    \
                let x: a.util.Id = a.util.make(4);\n    let y: b.util.Id = b.util.make(6);\n    \
                x.half() + y.half()\n}\n";
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n";
    fs::create_dir_all(source.join("a")).expect("folder");
    fs::create_dir_all(source.join("b")).expect("folder");
    fs::write(project.join("liyana.toml"), manifest).expect("manifest");
    fs::write(source.join("a/util.liy"), util("a")).expect("a");
    fs::write(source.join("b/util.liy"), util("b")).expect("b");
    // The editor has the newer text of the main file.
    fs::write(source.join("main.liy"), "module app.main;\n").expect("main");

    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let root = file_uri(&project);
    let params = json!({"rootUri": root, "capabilities": {}});
    let start = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": params});
    send_message(&mut stdin, &start);
    assert_eq!(read_message(&mut stdout)["id"], 0);
    let uri = file_uri(&source.join("main.liy"));
    let document = json!({"uri": uri, "languageId": "aic", "version": 1, "text": main});
    let params = json!({"textDocument": document});
    let open = json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": params});
    send_message(&mut stdin, &open);
    let mut id = 0;
    let mut ask = |method: &str, params: Value| {
        id += 1;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        send_message(&mut stdin, &message);
        // The diagnostics of the file can come first.
        loop {
            let answer = read_message(&mut stdout);
            if answer["id"] == id {
                return answer;
            }
        }
    };

    let at = |line: usize, text: &str, part: &str| {
        let row = main.lines().nth(line).expect("line");
        let start = row.find(text).expect("text") + text.find(part).expect("part");
        json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": start}})
    };
    let file_of = |uri: &Value| {
        let uri = uri.as_str().unwrap_or_default();
        uri.rsplit("/src/").next().unwrap_or_default().to_string()
    };
    for (line, text, part) in [
        (5, "b.util.Id", "Id"),
        (5, "b.util.make", "make"),
        (6, "y.half", "half"),
    ] {
        let definition = ask("textDocument/definition", at(line, text, part));
        let found = file_of(&definition["result"]["uri"]);
        assert_eq!(found, "b/util.liy", "{text}: {definition:#}");
        let hover = ask("textDocument/hover", at(line, text, part));
        let hover = hover["result"]["contents"]["value"]
            .as_str()
            .map(str::to_string);
        assert!(hover.is_some_and(|it| it.contains(part)), "{text}");

        let mut params = at(line, text, part);
        params["newName"] = json!("other");
        let rename = ask("textDocument/rename", params);
        let changes = rename["result"]["changes"].as_object().expect("changes");
        let mut files: Vec<String> = changes.keys().map(|uri| file_of(&json!(uri))).collect();
        files.sort();
        assert_eq!(files, ["b/util.liy", "main.liy"], "{text}: {rename:#}");
        let edits = changes[&uri].as_array().expect("edits");
        assert_eq!(edits.len(), 1, "{text}: {edits:#?}");
        assert_eq!(edits[0]["range"]["start"], at(line, text, part)["position"]);
    }

    let mut params = at(5, "b.util.make", "make");
    params["newName"] = json!("Id");
    let refused = ask("textDocument/rename", params);
    assert_eq!(refused["error"]["code"], -32803, "{refused:#}");
    let reason = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(reason.contains("`Id` is declared already"), "{reason}");

    ask("shutdown", Value::Null);
    drop(stdin);
    let status = child.wait().expect("wait lsp");
    assert!(status.success(), "status={status:?}");
}

/// The diagnostics and the quick fixes are for the text in the editor, and an error of
/// `liyana.toml` has a notification of its own until it is corrected.
#[test]
fn lsp_checks_the_text_of_the_editor_and_the_manifest() {
    let folder = tempdir().expect("tempdir");
    let project = folder.path().canonicalize().expect("path").join("app");
    let main = project.join("src/main.liy");
    let manifest = project.join("liyana.toml");
    fs::create_dir_all(project.join("src")).expect("folder");
    let good_manifest = "[package]\nname = \"app\"\n";
    fs::write(&manifest, good_manifest).expect("manifest");
    let saved = "fn main() -> Int {\n    0\n}\n";
    fs::write(&main, saved).expect("main");

    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut send = |id: Option<i32>, method: &str, params: Value| {
        let mut message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        if let Some(id) = id {
            message["id"] = json!(id);
        }
        send_message(&mut stdin, &message);
    };
    let mut answers = |count: usize| -> Vec<Value> {
        let answers = (0..count).map(|_| read_message(&mut stdout));
        answers.collect()
    };
    // The file and `code line:character` of each diagnostic.
    let shown = |answer: &Value| -> (String, Vec<String>) {
        let params = &answer["params"];
        let uri = params["uri"].as_str().expect("uri");
        let file = uri.rsplit('/').next().expect("file").to_string();
        let diagnostics = params["diagnostics"].as_array().expect("diagnostics");
        let diagnostics = diagnostics.iter().map(|it| {
            let start = &it["range"]["start"];
            format!("{} {}:{}", it["code"], start["line"], start["character"]).replace('"', "")
        });
        (file, diagnostics.collect())
    };
    let is = |file: &str, all: &[&str]| {
        let all = all.iter().map(|it| it.to_string());
        (file.to_string(), all.collect::<Vec<_>>())
    };
    let root = json!({"rootUri": file_uri(&project), "capabilities": {}});
    send(Some(1), "initialize", root);
    answers(1);
    let uri = file_uri(&main);
    let document = json!({"uri": uri, "languageId": "aic", "version": 1, "text": saved});
    send(
        None,
        "textDocument/didOpen",
        json!({"textDocument": document}),
    );
    assert_eq!(shown(&answers(1)[0]), is("main.liy", &[]));

    // The text is not saved, and the `;` is missing in it.
    let text = "// A comment.\nfn main() -> Int {\n    let x = 1\n    x\n}\n";
    let document = json!({"uri": uri, "version": 2});
    let changes = json!([{"text": text}]);
    let change = json!({"textDocument": document, "contentChanges": changes});
    send(None, "textDocument/didChange", change);
    let (file, found) = shown(&answers(1)[0]);
    assert_eq!((file.as_str(), found.len()), ("main.liy", 1), "{found:?}");
    let range = json!({"start": {"line": 0, "character": 0}, "end": {"line": 9, "character": 0}});
    let context = json!({"diagnostics": []});
    let request = json!({"textDocument": {"uri": uri}, "range": range, "context": context});
    send(Some(2), "textDocument/codeAction", request);
    let action = answers(1).remove(0);
    let edit = &action["result"][0]["edit"]["changes"][&uri][0];
    assert_eq!(edit["newText"], ";", "{action:#}");
    let at = edit["range"]["start"]["character"].as_u64().expect("place") as usize;
    let line = edit["range"]["start"]["line"].as_u64().expect("line");
    assert_eq!((line, at), (2, "    let x = 1".len()), "{action:#}");

    // An error of the manifest, and its end.
    let changes = json!([{"text": saved}]);
    let change = json!({"textDocument": {"uri": uri, "version": 3}, "contentChanges": changes});
    send(None, "textDocument/didChange", change);
    assert_eq!(shown(&answers(1)[0]), is("main.liy", &[]));
    fs::write(&manifest, "[package]\nname = app\n").expect("manifest");
    let save = json!({"textDocument": {"uri": uri}});
    send(None, "textDocument/didSave", save.clone());
    let found: Vec<_> = answers(2).iter().map(shown).collect();
    assert_eq!(
        found,
        [is("main.liy", &[]), is("liyana.toml", &["E2128 1:7"])]
    );
    fs::write(&manifest, good_manifest).expect("manifest");
    send(None, "textDocument/didSave", save.clone());
    let found: Vec<_> = answers(2).iter().map(shown).collect();
    assert_eq!(found, [is("main.liy", &[]), is("liyana.toml", &[])]);
    send(None, "textDocument/didSave", save);
    assert_eq!(shown(&answers(1)[0]), is("main.liy", &[]));

    // A new file that nobody saved yet.
    let uri = file_uri(&project.join("src/new.liy"));
    let text = "fn half(n: Int) -> Int { m / 2 }\n";
    let document = json!({"uri": uri, "languageId": "aic", "version": 1, "text": text});
    send(
        None,
        "textDocument/didOpen",
        json!({"textDocument": document}),
    );
    assert_eq!(shown(&answers(1)[0]), is("new.liy", &["E1208 0:25"]));

    send(Some(3), "shutdown", Value::Null);
    answers(1);
    drop(send);
    drop(stdin);
    let status = child.wait().expect("wait lsp");
    assert!(status.success(), "status={status:?}");
}

/// Each part of a module path leads to the file of the module: of the project, of a
/// package and of the `std` that an installed compiler uses.
#[test]
fn lsp_goes_to_the_file_of_a_module() {
    let folder = tempdir().expect("tempdir");
    let folder = folder.path().canonicalize().expect("path");
    let manifest =
        |name: &str, main: &str| format!("[package]\nname = \"{name}\"\nmain = \"{main}\"\n");
    let app = manifest("app", "src/main.liy") + "[dependencies]\nutil = { path = \"deps/util\" }\n";
    let main = "module app.main;\nimport std.io;\nimport shapes.main;\nimport util.math;\n\
                import app.gone;\n#[area]\nfn main() -> Int effects { io } capabilities { io } {\n    \
                let b: shapes.main.Area = shapes.main.Area { n: util.math.twice(2) };\n    \
                io.flush_stdout();\n    let text = f\"{math.twice(2)} {shapes.main.area(3)}\";\n    b.n\n}\n\
                fn gone() -> Int { 0 }\nfn area() -> Int { 0 }\n";
    let shapes = "// Shapes.\nmodule shapes.main;\npub struct Area { pub n: Int }\n\
                  pub fn area(n: Int) -> Int { n * n }\n";
    let math = "/// Numbers.\n\nmodule util.math;\npub fn twice(n: Int) -> Int { n * 2 }\n";
    for (file, text) in [
        ("app/liyana.toml", app.as_str()),
        ("app/src/main.liy", main),
        ("app/src/shapes/main.liy", shapes),
        (
            "app/deps/util/liyana.toml",
            &manifest("util", "src/math.liy"),
        ),
        ("app/deps/util/src/math.liy", math),
    ] {
        let file = folder.join(file);
        fs::create_dir_all(file.parent().expect("folder")).expect("make folder");
        fs::write(file, text).expect("write file");
    }
    let aic = folder.join("aic");
    support::copy_compiler(support::liyana().as_ref(), &aic);
    let mut child = Command::new(&aic)
        .arg("lsp")
        .current_dir(folder.join("app"))
        .env("LIYANA_HOME", folder.join("home"))
        .env_remove("LIYANA_STD_ROOT")
        .env_remove("AIC_STD_ROOT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let uri = file_uri(&folder.join("app/src/main.liy"));
    let document = json!({"uri": uri, "languageId": "aic", "version": 1, "text": main});
    let params = json!({"textDocument": document});
    let open = json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": params});
    send_message(&mut stdin, &open);

    let std = format!("home/toolchains/{}/std/io.liy", env!("CARGO_PKG_VERSION"));
    let std = std.as_str();
    let shapes = "app/src/shapes/main.liy";
    let math = "app/deps/util/src/math.liy";
    // The line, the text and the part of it with the cursor, and where it leads.
    let cases = [
        (0, "app.main", "app", "app/src/main.liy"),
        (1, "std.io", "std", std),
        (1, "std.io", "io", std),
        (2, "shapes.main", "shapes", shapes),
        (2, "shapes.main", "main", shapes),
        (3, "util.math", "util", math),
        (3, "util.math", "math", math),
        (7, "shapes.main.Area =", "shapes", shapes),
        (7, "shapes.main.Area =", "main", shapes),
        (7, "= shapes.main.Area", "main", shapes),
        (7, "util.math", "util", math),
        (8, "io.flush", "io", std),
        (9, "math.twice", "math", math),
        (9, "shapes.main", "main", shapes),
        // A module that is not there, and a word that is no name of the program.
        (4, "app.gone", "gone", ""),
        (5, "area", "area", ""),
    ];
    let mut ask = |id: usize, method: &str, params: Value| {
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        send_message(&mut stdin, &message);
        // The diagnostics of the file can come first.
        loop {
            let answer = read_message(&mut stdout);
            if answer["id"] == id {
                return answer["result"].clone();
            }
        }
    };
    for (id, (line, text, part, file)) in cases.into_iter().enumerate() {
        let row = main.lines().nth(line).expect("line");
        let start = row.find(text).expect("text") + text.find(part).expect("part");
        let place = json!({"line": line, "character": start});
        let params = json!({"textDocument": {"uri": uri}, "position": place});
        let found = ask(id, "textDocument/definition", params);
        if file.is_empty() {
            assert!(found.is_null(), "{text}: {found:#}");
            continue;
        }
        let file = folder.join(file);
        assert_eq!(found["uri"], file_uri(&file), "{text}, {part}: {found:#}");
        let declared = fs::read_to_string(&file).expect("read module");
        let declared = declared
            .lines()
            .position(|line| line.starts_with("module "));
        let start = json!({"line": declared.expect("module line"), "character": 0});
        assert_eq!(found["range"]["start"], start, "{text}, {part}");
    }
    let id = cases.len();
    ask(id, "shutdown", Value::Null);
    drop(stdin);
    assert!(child.wait().expect("wait lsp").success());
}

/// Hover and rename know the header of `impl[Item: Shape] Stack[Item]`.
#[test]
fn lsp_knows_the_type_parameters_of_an_impl() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    let main = "module app.main;\ntrait Shape[T] { fn area(self: T) -> Int; }\nstruct Stack[T] { item: T }\n\
                impl[Item: Shape] Stack[Item] {\n    fn total[U](self: Stack[Item], u: U) -> Int { self.item.area() }\n}\n\
                impl[Any] Shape[Stack[Any]] { fn area(self: Stack[Any]) -> Int { 1 } }\n\
                fn main() -> Int { Stack { item: Stack { item: 1 } }.total(2) }\n";
    fs::write(&path, main).expect("main");
    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let uri = file_uri(&path);
    let mut id = 0;
    let mut ask = |method: &str, params: Value| {
        id += 1;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        send_message(&mut stdin, &message);
        loop {
            let answer = read_message(&mut stdout);
            if answer["id"] == id {
                return answer;
            }
        }
    };
    let root = file_uri(dir.path());
    ask("initialize", json!({"rootUri": root, "capabilities": {}}));
    let at = |line: usize, text: &str, part: &str| {
        let row = main.lines().nth(line).expect("line");
        let start = row.find(text).expect("text") + text.find(part).expect("part");
        json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": start}})
    };

    let hover = ask("textDocument/hover", at(3, "Item: Shape", "Shape"));
    let shown = hover["result"]["contents"]["value"].as_str();
    assert!(
        shown.is_some_and(|it| it.contains("trait Shape")),
        "{hover:#}"
    );
    let symbols = ask("textDocument/documentSymbol", at(0, "module", "module"));
    // The methods of the type itself are below the type.
    let symbols = symbols["result"].to_string();
    for name in [
        "impl<Item: Shape> Stack<Item>",
        "impl<Any> Shape<Stack<Any>>",
    ] {
        assert!(symbols.contains(&format!("\"{name}\"")), "{symbols}");
    }

    let mut rename = |place: Value, new: &str| {
        let mut params = place;
        params["newName"] = json!(new);
        let answer = ask("textDocument/rename", params);
        if let Some(reason) = answer["error"]["message"].as_str() {
            return Err(reason.to_string());
        }
        let edits = answer["result"]["changes"].as_object().expect("changes");
        let edits = edits.values().flat_map(|it| it.as_array().expect("edits"));
        let places = edits.map(|edit| {
            let start = &edit["range"]["start"];
            let number = |name: &str| start[name].as_u64().expect("number");
            (number("line"), number("character"))
        });
        let mut places: Vec<_> = places.collect();
        places.sort_unstable();
        Ok(places)
    };
    // The type parameter: its declaration, the type of the block and the methods.
    let places = rename(at(4, "Stack[Item]", "Item"), "Element");
    assert_eq!(places, Ok(vec![(3, 5), (3, 24), (4, 28)]));
    let places = rename(at(3, "Item: Shape", "Shape"), "Form");
    assert_eq!(places, Ok(vec![(1, 6), (3, 11), (6, 10)]));
    let places = rename(at(3, "Stack[Item]", "Stack"), "Pile");
    let expected = [(2, 7), (3, 18), (4, 22), (6, 16), (6, 44), (7, 19), (7, 33)];
    assert_eq!(places, Ok(expected.to_vec()));
    for (place, new) in [
        (at(3, "[Item: Shape]", "Item"), "U"),
        (at(3, "[Item: Shape]", "Item"), "Stack"),
        (at(3, "Stack[Item]", "Stack"), "Item"),
    ] {
        let refused = rename(place, new);
        assert!(refused.is_err(), "{new}: {refused:?}");
    }

    ask("shutdown", Value::Null);
    drop(stdin);
    assert!(child.wait().expect("lsp exit").success());
}

/// `x?` that converts its error is code of the checker. It has the type of its
/// value, and not also the types of the two errors.
#[test]
fn lsp_finds_a_field_behind_a_converting_try() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    let main = "module app.main;\nimport std.traits;\nstruct Low { size: Int }\n\
                struct High { size: Int }\nstruct Item { size: Int }\n\
                impl IntoError[Low, High] { fn into_error(self: Low) -> High { High { size: 1 } } }\n\
                fn item() -> Result[Item, Low] { Ok(Item { size: 2 }) }\n\
                fn size() -> Result[Int, High] { Ok(item()?.size) }\nfn main() -> Int { 0 }\n";
    fs::write(&path, main).expect("main");
    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut ask = |id: u64, method: &str, params: Value| {
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        send_message(&mut stdin, &message);
        loop {
            let answer = read_message(&mut stdout);
            if answer["id"] == id {
                return answer;
            }
        }
    };
    let root = file_uri(dir.path());
    ask(
        1,
        "initialize",
        json!({"rootUri": root, "capabilities": {}}),
    );
    let row = main.lines().nth(7).expect("line");
    let start = row.find("size)").expect("field");
    let place = json!({"textDocument": {"uri": file_uri(&path)}, "position": {"line": 7, "character": start}});
    let answer = ask(2, "textDocument/definition", place);
    assert_eq!(answer["result"]["range"]["start"]["line"], 4, "{answer:#}");
    child.kill().expect("stop the server");
    child.wait().expect("the server ends");
}

/// Hover shows what a declared effect means, the definition is its declaration,
/// and between the braces of a clause the completion has effects only.
#[test]
fn lsp_knows_declared_effects() {
    let dir = tempdir().expect("tempdir");
    let source = dir.path().join("src");
    let storage = "module app.storage;\n\n/// Reads the order database.\npub effect db;\n\
                   pub fn orders() -> Int effects { db } capabilities { db } { 40 }\n";
    let main = "module app.main;\nimport app.storage;\n\
                fn total() -> Int effects { db } capabilities { db } { orders() }\n\
                fn main() -> Int { 0 }\n";
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n";
    fs::create_dir_all(source.join("app")).expect("folder");
    fs::write(dir.path().join("liyana.toml"), manifest).expect("manifest");
    fs::write(source.join("app/storage.liy"), storage).expect("storage");
    fs::write(source.join("main.liy"), main).expect("main");

    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let uri = file_uri(&source.join("main.liy"));
    let mut id = 0;
    let mut ask = |method: &str, params: Value| {
        id += 1;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        send_message(&mut stdin, &message);
        // The diagnostics of the file can come first.
        loop {
            let answer = read_message(&mut stdout);
            if answer["id"] == id {
                return answer["result"].clone();
            }
        }
    };
    let root = file_uri(dir.path());
    ask("initialize", json!({"rootUri": root, "capabilities": {}}));
    let at = |line: usize, text: &str| {
        let row = main.lines().nth(line).expect("line");
        let character = row.find(text).expect("text") + text.len();
        json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character - 1}})
    };

    let hover = ask("textDocument/hover", at(2, "fn total"));
    let hover = hover["contents"]["value"].as_str().unwrap_or_default();
    assert!(hover.contains("Reads the order database."), "{hover}");
    let hover = ask("textDocument/hover", at(2, "effects { db"));
    let hover = hover["contents"]["value"].as_str().unwrap_or_default();
    assert!(hover.contains("effect db"), "{hover}");
    assert!(hover.contains("Reads the order database."), "{hover}");

    let definition = ask("textDocument/definition", at(2, "capabilities { db"));
    let file = definition["uri"].as_str().unwrap_or_default();
    assert!(file.ends_with("app/storage.liy"), "{definition:#}");
    assert_eq!(definition["range"]["start"]["line"], 3, "{definition:#}");

    let completion = ask("textDocument/completion", at(2, "effects { db"));
    let items = completion["items"].as_array().or(completion.as_array());
    let labels: Vec<_> = (items.expect("items").iter())
        .filter_map(|it| it["label"].as_str())
        .collect();
    assert!(
        labels.contains(&"db") && labels.contains(&"io"),
        "{labels:?}"
    );
    assert!(!labels.contains(&"total"), "{labels:?}");

    ask("shutdown", Value::Null);
    drop(stdin);
    let status = child.wait().expect("wait lsp");
    assert!(status.success(), "status={status:?}");
}

/// An effect variable is a name of its function: hover says whose effects it stands
/// for, rename changes it in each clause, and a clause offers it.
#[test]
fn lsp_knows_effect_variables() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    let main = "module app.main;\n\
                fn apply[T, effect E](f: Fn(T) -> Int effects { E }, x: T) -> Int effects { E } { f(x) }\n\
                fn other[effect E](g: Fn() -> Int effects { E }) -> Int effects { E } { g() }\n\
                fn main() -> Int { apply(|n: Int| -> Int { n }, 1) + other(|| -> Int { 2 }) }\n";
    fs::write(&path, main).expect("main");
    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let uri = file_uri(&path);
    let mut id = 0;
    let mut ask = |method: &str, params: Value| {
        id += 1;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        send_message(&mut stdin, &message);
        loop {
            let answer = read_message(&mut stdout);
            if answer["id"] == id {
                return answer;
            }
        }
    };
    let root = file_uri(dir.path());
    ask("initialize", json!({"rootUri": root, "capabilities": {}}));
    // The last letter of `text`.
    let at = |line: usize, text: &str| {
        let row = main.lines().nth(line).expect("line");
        let character = row.find(text).expect("text") + text.len() - 1;
        json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character}})
    };

    let hover = ask("textDocument/hover", at(1, "x: T) -> Int effects { E"));
    let shown = hover["result"]["contents"]["value"].as_str();
    assert!(
        shown.is_some_and(|it| it.contains("effect E") && it.contains("of `f` in a call of `apply`")),
        "{hover:#}"
    );
    let definition = ask("textDocument/definition", at(1, "Fn(T) -> Int effects { E"));
    let start = &definition["result"]["range"]["start"];
    assert_eq!(*start, at(1, "[T, effect E")["position"], "{definition:#}");

    let completion = ask("textDocument/completion", at(1, "x: T) -> Int effects { E"));
    let items = &completion["result"];
    let items = items["items"].as_array().or(items.as_array());
    let labels: Vec<_> = (items.expect("items").iter())
        .filter_map(|it| it["label"].as_str())
        .collect();
    assert!(
        labels.contains(&"E") && labels.contains(&"io"),
        "{labels:?}"
    );

    // The variable of the other function keeps its name.
    let mut params = at(1, "[T, effect E");
    params["newName"] = json!("Work");
    let rename = ask("textDocument/rename", params);
    let changes = rename["result"]["changes"].as_object().expect("changes");
    let edits = changes
        .values()
        .flat_map(|it| it.as_array().expect("edits"));
    let mut places: Vec<_> = edits.map(|edit| edit["range"]["start"].clone()).collect();
    places.sort_by_key(|it| it["character"].as_u64());
    let expected = [
        "[T, effect E",
        "Fn(T) -> Int effects { E",
        "x: T) -> Int effects { E",
    ];
    let expected = expected.map(|text| at(1, text)["position"].clone());
    assert_eq!(places, expected, "{rename:#}");
    let mut params = at(1, "[T, effect E");
    params["newName"] = json!("T");
    let refused = ask("textDocument/rename", params);
    assert!(refused["error"]["message"].is_string(), "{refused:#}");

    ask("shutdown", Value::Null);
    drop(stdin);
    assert!(child.wait().expect("lsp exit").success());
}

/// The costs need the code of the whole program, so the hover has them only for a client
/// that asks. The others get the same answers as before there was the option.
#[test]
fn lsp_hover_says_what_a_call_costs_when_the_client_asks() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    let main = "module app.main;\n\
                import std.string;\n\
                #[no_alloc]\n\
                fn size(name: String) -> Int { name.len() }\n\
                fn main() -> Int { size(\"tea\") }\n";
    fs::write(&path, main).expect("main");
    let mut child = Command::new(support::liyana())
        .arg("lsp")
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let uri = file_uri(&path);
    let mut id = 0;
    let mut send = |method: &str, params: Value| {
        let mut message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        if ["textDocument/didOpen", "workspace/didChangeConfiguration"].contains(&method) {
            send_message(&mut stdin, &message);
            return Value::Null;
        }
        id += 1;
        message["id"] = json!(id);
        send_message(&mut stdin, &message);
        loop {
            let answer = read_message(&mut stdout);
            if answer["id"] == id {
                return answer["result"].clone();
            }
        }
    };
    let place = json!({"textDocument": {"uri": uri}, "position": {"line": 3, "character": 4}});
    let root = file_uri(dir.path());
    let setting = |name: &str, is_on: bool| json!({name: {"hover": {"ownership": is_on}}});

    let params = json!({"rootUri": root, "capabilities": {}});
    let init = send("initialize", params.clone());
    assert_eq!(init["capabilities"]["experimental"], Value::Null);
    let without = send("textDocument/hover", place.clone());
    let text = |hover: &Value| {
        hover["contents"]["value"]
            .as_str()
            .expect("text")
            .to_string()
    };
    assert!(!text(&without).contains("Costs of a call"), "{without:#}");

    let mut asking = params;
    asking["initializationOptions"] = setting("liyana", true);
    let init = send("initialize", asking);
    let experimental = &init["capabilities"]["experimental"];
    // An editor from before the new name looks for its own one.
    for name in ["liyana", "aic"] {
        assert_eq!(experimental[name], setting(name, true)[name]);
    }
    let hover = text(&send("textDocument/hover", place.clone()));
    for line in ["app.main::size: none\n", "#[no_alloc]: kept\n"] {
        assert!(hover.contains(line), "{hover}");
    }
    assert!(hover.contains("liyana check "), "{hover}");

    // The text in the editor counts, not the one on the disk.
    let edited = main.replace("name.len()", "f\"{name}!\".len()");
    let open = json!({"uri": uri, "languageId": "liyana", "version": 1, "text": edited});
    send("textDocument/didOpen", json!({"textDocument": open}));
    let hover = text(&send("textDocument/hover", place.clone()));
    assert!(hover.contains("#[no_alloc]: broken\n"), "{hover}");
    assert!(hover.contains("\n  4:32 "), "{hover}");

    // The former name of a setting works, and the present one counts when both are there.
    let both =
        json!({"liyana": setting("liyana", true)["liyana"], "aic": setting("aic", false)["aic"]});
    for (settings, is_on) in [
        (setting("aic", false), false),
        (both, true),
        (setting("liyana", false), false),
        (setting("aic", true), true),
        (json!({"liyana": {"trace": {"server": "off"}}}), true),
        (
            json!({"liyana": {}, "aic": {"hover": {"ownership": false}}}),
            false,
        ),
    ] {
        let change = json!({ "settings": settings });
        send("workspace/didChangeConfiguration", change.clone());
        let hover = send("textDocument/hover", place.clone());
        assert_eq!(hover == without, !is_on, "{change}: {hover:#}");
    }

    send("shutdown", Value::Null);
    drop(stdin);
    assert!(child.wait().expect("lsp exit").success());
}

/// A running `liyana lsp` for a project in a folder of its own.
struct Editor {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    id: u64,
    source: PathBuf,
    _folder: tempfile::TempDir,
}

impl Editor {
    fn new(files: &[(&str, &str)], capabilities: Value) -> Self {
        let folder = tempdir().expect("tempdir");
        let project = folder.path().canonicalize().expect("path").join("app");
        let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n";
        for (name, text) in files.iter().chain([&("liyana.toml", manifest)]) {
            let path = project.join(name);
            fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            fs::write(path, text).expect("file");
        }
        let mut child = Command::new(support::liyana())
            .arg("lsp")
            .current_dir(&project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn lsp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let mut editor = Self {
            child,
            stdin,
            stdout,
            id: 0,
            source: project.clone(),
            _folder: folder,
        };
        let params = json!({"rootUri": file_uri(&project), "capabilities": capabilities});
        let answer = editor.ask("initialize", params);
        let capabilities = &answer["capabilities"];
        assert_eq!(capabilities["referencesProvider"], true);
        assert!(capabilities["signatureHelpProvider"].is_object());
        editor
    }

    fn uri(&self, name: &str) -> String {
        file_uri(&self.source.join(name))
    }

    fn open(&mut self, name: &str, text: &str) {
        let document = json!({
            "uri": self.uri(name), "languageId": "aic", "version": 1, "text": text
        });
        let params = json!({"textDocument": document});
        let message = json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": params});
        send_message(&mut self.stdin, &message);
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let message = json!({
            "jsonrpc": "2.0", "id": self.id, "method": method, "params": params
        });
        send_message(&mut self.stdin, &message);
        // The diagnostics of the files can come first.
        loop {
            let answer = read_message(&mut self.stdout);
            if answer["id"] == self.id {
                assert!(answer["error"].is_null(), "{method}: {answer:#}");
                return answer["result"].clone();
            }
        }
    }

    /// The parameters of a request for the place of `^` in `mark`, a part of `text`.
    fn at(&self, name: &str, text: &str, mark: &str) -> Value {
        let (before, after) = mark.split_once('^').expect("mark");
        let start = text.find(&format!("{before}{after}")).expect(mark) + before.len();
        let line = text[..start].matches('\n').count();
        let column = start - text[..start].rfind('\n').map_or(0, |at| at + 1);
        json!({
            "textDocument": {"uri": self.uri(name)},
            "position": {"line": line, "character": column}
        })
    }

    /// `file:line` of all references to the name at `mark`.
    fn references(
        &mut self,
        name: &str,
        text: &str,
        mark: &str,
        with_declaration: bool,
    ) -> Vec<String> {
        let mut params = self.at(name, text, mark);
        params["context"] = json!({"includeDeclaration": with_declaration});
        let found = self.ask("textDocument/references", params);
        let project = format!("{}/", file_uri(&self.source));
        let places = found.as_array().expect("places").iter().map(|place| {
            let uri = place["uri"].as_str().expect("uri");
            let file = uri.strip_prefix(&project);
            let file = file.unwrap_or_else(|| uri.rsplit('/').next().expect("name"));
            let line = place["range"]["start"]["line"].as_u64().expect("line") + 1;
            format!("{file}:{line}")
        });
        places.collect()
    }

    /// The help at the cursor `^` of `text`: the signature, and the current parameter.
    fn arguments(&mut self, name: &str, text: &str) -> Option<(String, String)> {
        let clean = text.replace('^', "");
        self.open(name, &clean);
        let line = text
            .lines()
            .find(|line| line.contains('^'))
            .expect("cursor");
        let params = self.at(name, &clean, line);
        let help = self.ask("textDocument/signatureHelp", params);
        let signature = help["signatures"][0]["label"].as_str()?.to_string();
        let active = help["activeParameter"].as_u64().expect("number") as usize;
        let current = match &help["signatures"][0]["parameters"][active]["label"] {
            Value::String(label) => label.clone(),
            Value::Array(place) => {
                let at = |index: usize| place[index].as_u64().expect("place") as usize;
                signature[at(0)..at(1)].to_string()
            }
            _ => String::new(),
        };
        Some((signature, current))
    }

    fn close(mut self) {
        self.ask("shutdown", Value::Null);
        drop(self.stdin);
        let status = self.child.wait().expect("wait lsp");
        assert!(status.success(), "status={status:?}");
    }
}

const SHAPES: &str = "module app.shapes;
pub trait Shape[T] { fn grow(self: T, by: Int, times: Int) -> Int; }
pub struct Square { pub side: Int }
impl Square { pub fn scaled(self, by: Int, name: String) -> Int { self.side * by } }
impl Shape[Square] { fn grow(self: Square, by: Int, times: Int) -> Int { self.side + by * times } }
/// The area of a rectangle.
pub fn area(width: Int, height: Int) -> Int { width * height }
pub fn twice(width: Int) -> Int { area(width, 2) }
";

/// The uses of a function are in the files of the program, in a test that is a program of
/// its own, in changed text that is not saved, and in a new file that is not on the disk.
#[test]
fn lsp_finds_all_references_in_the_files_of_a_project() {
    let main = "module app.main;\nimport app.shapes;\nfn main() -> Int { 0 }\n";
    let other = "module app.other;\npub fn area(n: Int) -> Int { n }\n";
    let check = "module check;\nimport app.shapes;\nimport std.testing;\n\
                 fn check_area() -> () effects { panic } {\n    \
                 assert_eq(shapes.area(2, 3), 6);\n    \
                 assert_eq(shapes.Square { side: 2 }.scaled(3, \"a\"), 6);\n}\n";
    let files = [
        ("src/main.liy", main),
        ("src/shapes.liy", SHAPES),
        ("src/other.liy", other),
        ("tests/check.liy", check),
    ];
    let mut editor = Editor::new(&files, json!({}));
    let changed = "module app.main;\nimport app.shapes;\nimport app.other;\n\
                   fn main() -> Int {\n    \
                   let text = f\"{shapes.area(1, 2)}\";\n    \
                   let s = shapes.Square { side: 4 };\n    \
                   other.area(3) + s.scaled(2, text) + s.side\n}\n";
    editor.open("src/main.liy", changed);
    let new = "module app.new;\nimport app.shapes;\npub fn four() -> Int { shapes.area(2, 2) }\n";
    editor.open("src/new.liy", new);

    let uses = [
        "src/main.liy:5",
        "src/new.liy:3",
        "src/shapes.liy:7",
        "src/shapes.liy:8",
        "tests/check.liy:5",
    ];
    // The answer is the same from the declaration and from a use.
    for (name, text, mark) in [
        ("src/shapes.liy", SHAPES, "pub fn ^area"),
        ("src/main.liy", changed, "{shapes.^area"),
        ("tests/check.liy", check, "shapes.^area"),
    ] {
        assert_eq!(editor.references(name, text, mark, true), uses, "{mark}");
    }
    let without = editor.references("src/shapes.liy", SHAPES, "pub fn ^area", false);
    let calls = uses.iter().filter(|it| **it != "src/shapes.liy:7");
    assert_eq!(without, calls.copied().collect::<Vec<_>>());

    let scaled = ["src/main.liy:7", "src/shapes.liy:4", "tests/check.liy:6"];
    let found = editor.references("src/main.liy", changed, "s.^scaled", true);
    assert_eq!(found, scaled);
    let found = editor.references("src/shapes.liy", SHAPES, "twice(^width", true);
    assert_eq!(found, ["src/shapes.liy:8", "src/shapes.liy:8"]);
    let found = editor.references("src/other.liy", other, "module app.^other", true);
    assert_eq!(
        found,
        ["src/main.liy:3", "src/main.liy:7", "src/other.liy:1"]
    );
    let found = editor.references("src/other.liy", other, "-> ^Int", true);
    assert_eq!(found, Vec::<String>::new());
    editor.close();
}

/// `v.len()` calls the function `vec_len` of `std.vec`.
#[test]
fn lsp_finds_both_names_of_a_function_of_std() {
    let main = "module app.main;\nimport std.vec;\nfn main() -> Int {\n    \
                let v = [1, 2];\n    v.len()\n        + vec.vec_len(v)\n}\n";
    let mut editor = Editor::new(&[("src/main.liy", main)], json!({}));
    let short = editor.references("src/main.liy", main, "v.^len", false);
    let long = editor.references("src/main.liy", main, "vec.^vec_len", false);
    assert_eq!(short, long);
    let of_main = short.iter().filter(|it| it.starts_with("src/"));
    let of_main: Vec<_> = of_main.map(String::as_str).collect();
    assert_eq!(of_main, ["src/main.liy:5", "src/main.liy:6"]);
    editor.close();
}

#[test]
fn lsp_shows_the_arguments_of_functions_and_methods() {
    let main = "module app.main;\nfn main() -> Int { 0 }\n";
    let files = [("src/main.liy", main), ("src/shapes.liy", SHAPES)];
    let place = json!({"parameterInformation": {"labelOffsetSupport": true}});
    let places = json!({
        "textDocument": {"signatureHelp": {"signatureInformation": place}}
    });
    let area = "fn area(width: Int, height: Int) -> Int";
    let scaled = "fn scaled(self: Self, by: Int, name: String) -> Int";
    let grow = "fn grow(self: T, by: Int, times: Int) -> Int";
    let grow_square = "fn grow(self: Square, by: Int, times: Int) -> Int";
    let replace = "fn replace(s: String, from: String, to: String) -> String";
    let cases = [
        ("    let a = shapes.area(^\n", area, "width: Int"),
        (
            "    let a = shapes.area(1, ^\n    let b = 2;\n",
            area,
            "height: Int",
        ),
        ("    let a = shapes.area(1, ^2);\n", area, "height: Int"),
        ("    let a = shapes.area(height: ^\n", area, "height: Int"),
        ("    if shapes.area(1, ^) { }\n", area, "height: Int"),
        (
            "    let a = f\"{shapes.area(1, ^)}\";\n",
            area,
            "height: Int",
        ),
        ("    let a = s.scaled(^\n", scaled, "by: Int"),
        (
            "    let a = s.scaled(shapes.area(1, 2), ^)\n",
            scaled,
            "name: String",
        ),
        (
            "    let a = shapes.Square::scaled(^\n",
            scaled,
            "self: Self",
        ),
        ("    let a = s.grow(1, ^\n", grow_square, "times: Int"),
        ("    let a = shape.grow(1, ^\n", grow, "times: Int"),
        (
            "    let a = \"tea\".replace(\"t\", ^\n",
            replace,
            "to: String",
        ),
        ("    let a = string.replace(^\n", replace, "s: String"),
    ];
    for capabilities in [places, json!({})] {
        let mut editor = Editor::new(&files, capabilities);
        for (code, signature, current) in cases {
            let text = format!(
                "module app.main;\nimport app.shapes;\nimport std.string;\n\
                 fn work[T: shapes.Shape](shape: T, s: shapes.Square) -> Int {{\n{code}    0\n}}\n\
                 fn main() -> Int {{ 0 }}\n"
            );
            let found = editor.arguments("src/main.liy", &text);
            let expected = (signature.to_string(), current.to_string());
            assert_eq!(found, Some(expected), "{code}");
        }
        let text = "module app.main;\nfn main() -> Int {\n    unknown(^\n    0\n}\n";
        assert_eq!(editor.arguments("src/main.liy", text), None);
        editor.close();
    }
}
