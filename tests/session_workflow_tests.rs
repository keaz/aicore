//! Run real clients in disposable copies. Neither CLI nor daemon may rely on
//! process-local state, a particular spelling of the root, or fixed session IDs.
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const ENTRY: &str = "src/main.liy";
const MANIFEST: &str = "liyana.toml";
const PLAN: &str = "plans/valid_plan.json";
const STATE: &str = ".liyana-sessions/state.json";

fn fixture() -> TempDir {
    let dir = tempdir().unwrap();
    copy_fixture(dir.path());
    dir
}

fn copy_fixture(root: &Path) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/e7/session_protocol");
    for path in [
        MANIFEST,
        ENTRY,
        PLAN,
        "patches/valid_add.json",
        "patches/valid_modify.json",
    ] {
        let dest = root.join(path);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(src.join(path), dest).unwrap();
    }
}

fn cli(root: &Path, args: &[&str], status: i32) -> Value {
    let out = Command::new(support::liyana())
        .current_dir(root)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(status),
        "{args:?} {} {stderr} {stdout}",
        out.status
    );
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?} {stderr} {stdout}: {e}"))
}

fn session(root: &Path, args: &[&str], status: i32) -> Value {
    cli(root, &[&["session"][..], args].concat(), status)
}

fn create(root: &Path) -> String {
    session(root, &["create"], 0)["session"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

struct Daemon {
    child: Child,
    stdout: BufReader<ChildStdout>,
    id: u64,
}

impl Daemon {
    fn start(root: &Path) -> Self {
        let mut child = Command::new(support::liyana())
            .arg("daemon")
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdout,
            id: 0,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let input = self.child.stdin.as_mut().unwrap();
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0", "id":self.id, "method":method, "params":params})
        )
        .unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["id"], self.id);
        value
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        let reply = self.request(method, params);
        assert!(reply.get("error").is_none(), "{method} {reply}");
        reply["result"].clone()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

#[test]
fn published_legacy_lock_example_matches_the_collaboration_project() {
    let dir = fixture();
    let root = dir.path();
    create(root);
    let owner = create(root);
    let grant = session(
        root,
        &[
            "lock",
            "acquire",
            &owner,
            "--for",
            "function",
            "handle_result",
            "--now-ms",
            "1000",
            "--operation-id",
            "op-valid-modify",
        ],
        0,
    );
    let example =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/agent/protocol_session.json");
    assert_eq!(grant, read_json(&example));
}

#[test]
fn session_root_is_shared_by_cli_and_daemon_in_either_order() {
    for daemon_first in [false, true] {
        let dir = fixture();
        let root = dir.path();
        let mut daemon = Daemon::start(root);
        let a = create(root);
        let b = daemon.rpc("session.create", json!({"project":ENTRY}))["session"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(a, b);
        let mut aliases = vec![
            PathBuf::from("."),
            root.to_owned(),
            "src".into(),
            ENTRY.into(),
        ];
        #[cfg(unix)]
        {
            let alias = dir.path().join("alias");
            // A file link avoids a recursive source tree.
            std::os::unix::fs::symlink(root.join(ENTRY), &alias).unwrap();
            aliases.push(alias);
        }
        let acquire = |id: &str, code| {
            session(
                root,
                &[
                    "lock",
                    "acquire",
                    id,
                    "--project",
                    "src",
                    "--for",
                    "function",
                    "handle_result",
                ],
                code,
            )
        };
        let lock = |id: &str| json!({"project":ENTRY,"session_id":id,"target":["function","handle_result"]});
        let (grant, denial) = if daemon_first {
            (daemon.rpc("session.lock.acquire", lock(&b)), acquire(&a, 1))
        } else {
            (acquire(&b, 0), daemon.rpc("session.lock.acquire", lock(&a)))
        };
        assert_eq!(grant["ok"], true);
        assert_eq!(denial["denied_by"], b);
        assert_eq!(grant["target"]["file"], ENTRY);
        let path = root.join(PLAN);
        let mut plan = read_json(&path);
        plan["operations"][0]["session_id"] = json!(a);
        plan["operations"][1]["session_id"] = json!(b);
        write_json(&path, &plan);
        for alias in &aliases {
            let alias = alias.to_str().unwrap();
            let listing = session(root, &["list", "--project", alias], 0);
            assert_eq!(listing["locks"][0]["session_id"], b);
            assert_eq!(
                listing,
                daemon.rpc("session.list", json!({"project":alias}))
            );
            for command in ["conflicts", "merge"] {
                let result = session(root, &[command, PLAN, "--project", alias], 0);
                assert_eq!(result["ok"], true);
                assert_eq!(
                    result,
                    daemon.rpc(
                        &format!("session.{command}"),
                        json!({"project":alias,"plan":PLAN})
                    )
                );
            }
        }
        let released = if daemon_first {
            session(
                root,
                &[
                    "lock",
                    "release",
                    &b,
                    "--for",
                    "handle_result",
                    "--project",
                    ENTRY,
                ],
                0,
            )
        } else {
            daemon.rpc("session.lock.release", lock(&b))
        };
        assert_eq!(released["ok"], true);
        assert!(!root.join("src/.liyana-sessions").exists());
        let nested = root.join("other");
        copy_fixture(&nested);
        let other = daemon.rpc("session.create", json!({"project":"other/src"}));
        assert_eq!(other["session"]["id"], a);
        assert_eq!(
            session(root, &["list"], 0)["sessions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}

#[test]
fn session_loose_sources_and_divergent_registries() {
    let dir = fixture();
    let root = dir.path();
    let mut daemon = Daemon::start(root);
    fs::remove_file(root.join(MANIFEST)).unwrap();
    let id = create(root);
    assert_eq!(
        daemon.rpc("session.list", json!({"project":ENTRY}))["sessions"][0]["id"],
        id
    );
    assert_eq!(
        session(root, &["list", "--project", "src"], 0)["sessions"][0]["id"],
        id
    );
    let loose = root.join("loose");
    fs::create_dir(&loose).unwrap();
    fs::copy(root.join(ENTRY), loose.join("file.liy")).unwrap();
    create(&loose);
    assert_eq!(
        daemon.rpc("session.list", json!({"project":"loose/file.liy"}))["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let dir = fixture();
    let root = dir.path();
    create(root);
    let old = root.join("src").join(STATE);
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    let before = fs::read(root.join(STATE)).unwrap();
    fs::write(&old, b"old registry").unwrap();
    let error = Command::new(support::liyana())
        .current_dir(root)
        .args(["session", "create", "--project", "."])
        .output()
        .unwrap();
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("back up"));
    let mut daemon = Daemon::start(root);
    let reply = daemon.request("session.list", json!({"project":"src"}));
    assert!(reply.to_string().contains("divergent"));
    let rejection = modern(root, &["list", "--project", "src"], 1);
    assert_eq!(
        rejection,
        daemon.rpc("session.list", json!({"protocol":"1.2","project":"src"}))
    );
    assert_eq!(rejection["error"]["kind"], "divergent_registry");
    assert_eq!(rejection["error"]["recovery"], "reconcile_registries");
    assert_eq!(fs::read(old).unwrap(), b"old registry");
    assert_eq!(fs::read(root.join(STATE)).unwrap(), before);
}

#[test]
fn session_rename_preserves_owners_and_refuses_shadowed_registries() {
    let dir = fixture();
    let root = dir.path();
    let owner = create(root);
    let other = create(root);
    lock(root, &owner, "handle_result", 10, 0);
    let original = fs::read(root.join(STATE)).unwrap();
    let former = root.join(".aic-sessions");
    let present = root.join(".liyana-sessions");
    fs::rename(&present, &former).unwrap();
    let mut daemon = Daemon::start(root);
    let denied = daemon.rpc(
        "session.lock.acquire",
        json!({
            "session_id":other, "target":["function","handle_result"], "now_ms":20, "project":"src"
        }),
    );
    assert_eq!(denied["denied_by"], owner);
    assert_eq!(
        lock(root, &other, "handle_result", 21, 1)["denied_by"],
        owner
    );
    assert!(!present.exists());
    fs::create_dir(&present).unwrap();
    let before = fs::read(former.join("state.json")).unwrap();
    assert_eq!(before, original);
    for pending in [false, true] {
        if pending {
            fs::rename(former.join("state.json"), present.join("state.json")).unwrap();
            fs::create_dir(former.join("pending-apply")).unwrap();
        }
        let denied = modern(root, &["create"], 1);
        assert_eq!(
            denied,
            daemon.rpc("session.create", json!({"protocol":"1.2","project":ENTRY}))
        );
        assert_eq!(denied["error"]["kind"], "divergent_registry");
        assert_eq!(denied["error"]["recovery"], "reconcile_registries");
        let (selected, unused) = if pending {
            (&present, &former)
        } else {
            (&former, &present)
        };
        assert_eq!(fs::read(selected.join("state.json")).unwrap(), original);
        assert!(!unused.join("state.json").exists());
    }
    assert!(former.join("pending-apply").is_dir());
}

#[test]
fn a_loose_checkpoint_observes_the_same_publication_guard_as_sessions() {
    let dir = fixture();
    let root = dir.path();
    fs::remove_file(root.join(MANIFEST)).unwrap();
    let checkpoint = cli(root, &["checkpoint", "create", "--project", "src"], 0);
    let id = checkpoint["checkpoint"]["id"].as_str().unwrap();
    let pending = root.join(".liyana-sessions/pending-apply");
    fs::create_dir_all(&pending).unwrap();
    let changed = b"// another version\n";
    fs::write(root.join(ENTRY), changed).unwrap();
    for args in [
        vec!["create", "--project", ENTRY],
        vec!["restore", id, "--project", "src"],
    ] {
        let out = Command::new(support::liyana())
            .current_dir(root)
            .arg("checkpoint")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?} {out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("session recover"));
        assert_eq!(fs::read(root.join(ENTRY)).unwrap(), changed);
        assert!(pending.is_dir());
    }
    assert!(!root.join("src/.liyana-sessions").exists());
}

fn lock(root: &Path, id: &str, name: &str, now: u64, status: i32) -> Value {
    session(
        root,
        &[
            "lock",
            "acquire",
            id,
            "--for",
            "function",
            name,
            "--now-ms",
            &now.to_string(),
        ],
        status,
    )
}

#[test]
fn a_live_lease_survives_new_offsets_and_legacy_state() {
    let dir = fixture();
    let root = dir.path();
    let first = create(root);
    let owner = create(root);
    let original = fs::read_to_string(root.join(ENTRY)).unwrap();
    let grant = lock(root, &owner, "handle_result", 100, 0);
    let key = &grant["target"]["key"];
    let mut old = read_json(&root.join(STATE));
    old["schema_version"] = json!(1);
    old["locks"][0]["target"]["key"] = json!(format!(
        "function:demo.session:handle_result:{ENTRY}:{}",
        grant["target"]["span_start"]
    ));
    write_json(&root.join(STATE), &old);
    let mut daemon = Daemon::start(root);
    for code in [
        original.replace("    x\n", "    x + 1\n"),
        original.replace("\n\n", "\n"),
        format!("// new comment\n{original}"),
    ] {
        fs::write(root.join(ENTRY), &code).unwrap();
        let denied = daemon.rpc(
            "session.lock.acquire",
            json!({"session_id":first,"target":["fn","demo.session.handle_result"],"now_ms":101}),
        );
        assert_eq!(denied["denied_by"], owner);
        assert_eq!(denied["target"]["key"], *key);
        assert_ne!(
            denied["target"]["span_start"],
            grant["target"]["span_start"]
        );
        assert_eq!(
            session(root, &["merge", PLAN, "--now-ms", "102"], 0)["valid"],
            true
        );
        let listed = session(root, &["list", "--now-ms", "103"], 0);
        assert_eq!(listed["locks"].as_array().unwrap().len(), 1);
        assert_eq!(listed["locks"][0]["target"], denied["target"]);
        assert_eq!(fs::read_to_string(root.join(ENTRY)).unwrap(), code);
    }
    assert_eq!(
        session(
            root,
            &[
                "lock",
                "release",
                &owner,
                "--for",
                "function",
                "handle_result",
                "--now-ms",
                "104"
            ],
            0
        )["ok"],
        true
    );
    assert_eq!(lock(root, &first, "handle_result", 105, 0)["ok"], true);
    let mut current = read_json(&root.join(STATE));
    assert_ne!(current["schema_version"], 1);
    current["schema_version"] = json!(999);
    write_json(&root.join(STATE), &current);
    let rejected = daemon.request("session.list", json!({}));
    assert!(rejected.to_string().contains("unsupported session state"));
    assert_eq!(read_json(&root.join(STATE)), current);
}

#[test]
fn selectors_distinguish_owners_and_modules_and_never_follow_a_reused_offset() {
    let dir = fixture();
    let root = dir.path();
    let a = create(root);
    let b = create(root);
    let source = "module demo.app;\nstruct P { x: Int }\nstruct Q { x: Int }\nimpl P { fn f(self) -> Int { 1 } }\nimpl Q { fn f(self) -> Int { 2 } }\nfn named() -> Int { 4 }\nfn main() -> Int { 0 }\n";
    fs::write(root.join(ENTRY), source).unwrap();
    fs::write(
        root.join("src/other.liy"),
        "module demo.other;\nfn named() -> Int { 7 }\n",
    )
    .unwrap();
    let p = lock(root, &a, "P::f", 1, 0);
    let q = lock(root, &b, "Q::f", 2, 0);
    assert_ne!(p["target"]["key"], q["target"]["key"]);
    let history = modern(root, &["activity", "--after", "2"], 0);
    assert_eq!(
        history["events"][0]["selectors"],
        json!(["function demo.app.P::f"])
    );
    assert_eq!(
        history["events"][1]["selectors"],
        json!(["function demo.app.Q::f"])
    );
    assert_eq!(lock(root, &b, "demo.app.P::f", 3, 1)["denied_by"], a);
    let left = lock(root, &a, "demo.app.named", 4, 0);
    let right = lock(root, &b, "demo.other.named", 5, 0);
    assert_ne!(left["target"]["key"], right["target"]["key"]);
    let ambiguous = Command::new(support::liyana())
        .current_dir(root)
        .args([
            "session", "lock", "acquire", &a, "--for", "function", "named",
        ])
        .output()
        .unwrap();
    assert!(!ambiguous.status.success());
    fs::write(root.join(ENTRY), source.replace("named", "other")).unwrap();
    let replacement = lock(root, &b, "other", 6, 0);
    assert_eq!(
        replacement["target"]["span_start"],
        left["target"]["span_start"]
    );
    assert_ne!(replacement["target"]["key"], left["target"]["key"]);
    fs::write(
        root.join(ENTRY),
        source.replace("fn named() -> Int { 4 }\n", ""),
    )
    .unwrap();
    let listed = session(root, &["list", "--now-ms", "7"], 0);
    assert!(listed["locks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["target"]["key"] == left["target"]["key"] && l["session_id"] == a));
}

#[test]
fn eight_processes_have_one_winner_before_and_after_an_offset_change() {
    let dir = fixture();
    let root = dir.path();
    let ids: Vec<_> = (0..8).map(|_| create(root)).collect();
    let requests: Vec<_> = ids
        .iter()
        .map(|id| {
            args(&[
                "session",
                "lock",
                "acquire",
                id,
                "--for",
                "handle_result",
                "--now-ms",
                "12",
            ])
        })
        .collect();
    let mut owner = None;
    for round in 0..2 {
        let results = race(root, &requests);
        let winners: Vec<_> = results.iter().filter(|r| r["ok"] == true).collect();
        assert_eq!(winners.len(), 1, "{results:?}");
        let current = &winners[0]["session_id"];
        assert_eq!(owner.get_or_insert_with(|| current.clone()), current);
        for other in results.iter().filter(|r| r["ok"] == false) {
            assert_eq!(other["denied_by"], winners[0]["session_id"]);
        }
        if round == 0 {
            let source = fs::read_to_string(root.join(ENTRY)).unwrap();
            fs::write(root.join(ENTRY), format!("// change\n{source}")).unwrap();
            assert_eq!(
                session(root, &["list", "--now-ms", "12"], 0)["locks"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
        }
    }
}

fn schema(payload: &Value) {
    let version = match payload["protocol_version"].as_str().unwrap() {
        "1.0" => "",
        "1.2" => "-1.2",
        other => panic!("unexpected session version {other}"),
    };
    let schema = read_json(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "docs/agent-tooling/schemas/session-response{version}.schema.json"
    )));
    let compiled = jsonschema::JSONSchema::compile(&schema).unwrap();
    let result = compiled.validate(payload);
    if let Err(errors) = result {
        panic!(
            "{}: {payload}",
            errors
                .map(|err| err.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}

#[test]
fn preflight_and_merge_share_the_clock_and_never_write() {
    let dir = fixture();
    let root = dir.path();
    let foreign = create(root);
    let owner = create(root);
    let mut daemon = Daemon::start(root);
    let check = |daemon: &mut Daemon, now: u64, kind: Option<&str>| {
        let before = fs::read(root.join(STATE)).unwrap();
        let source = fs::read(root.join(ENTRY)).unwrap();
        let mut previous = None;
        for command in ["conflicts", "merge"] {
            let cli = session(
                root,
                &[command, PLAN, "--now-ms", &now.to_string()],
                i32::from(kind.is_some()),
            );
            let rpc = daemon.rpc(
                &format!("session.{command}"),
                json!({"plan":PLAN,"now_ms":now}),
            );
            assert_eq!(cli, rpc);
            schema(&cli);
            if let Some(kind) = kind {
                let cause = &cli["conflicts"][0];
                assert_eq!(cause["kind"], kind);
                assert_eq!(cause["operation_ids"][0], "op-valid-modify");
                assert_eq!(cause["symbol"]["name"], "handle_result");
                assert_eq!(cause["sessions"][0], owner);
            } else {
                assert_eq!(cli["conflicts"], json!([]));
            }
            if let Some(prior) = previous {
                assert_eq!(cli["conflicts"], prior);
            }
            previous = Some(cli["conflicts"].clone());
        }
        assert_eq!(fs::read(root.join(STATE)).unwrap(), before);
        assert_eq!(fs::read(root.join(ENTRY)).unwrap(), source);
    };
    check(&mut daemon, 100, Some("lock_missing"));
    let overlap = session(root, &["conflicts", PLAN, "--overlap-only"], 0);
    assert_eq!(overlap["overlap_only"], true);
    assert!(overlap.get("receipt").is_none());
    schema(&overlap);
    assert_eq!(
        overlap,
        daemon.rpc(
            "session.conflicts",
            json!({"plan":PLAN,"overlap_only":true})
        )
    );
    lock(root, &foreign, "handle_result", 100, 0);
    check(&mut daemon, 101, Some("lock_ownership"));
    check(&mut daemon, 30_100, Some("lock_expired"));
    let grant = lock(root, &owner, "handle_result", 30_100, 0);
    assert_eq!(grant["reclaimed_from"], foreign);
    check(&mut daemon, 60_099, None);
    check(&mut daemon, 60_100, Some("lock_expired"));
}

#[test]
fn plan_order_is_independent_of_assignments_and_filenames() {
    for swap in [false, true] {
        let dir = fixture();
        let root = dir.path();
        let first = create(root);
        let second = create(root);
        let (adder, modifier) = if swap {
            (&second, &first)
        } else {
            (&first, &second)
        };
        let src = fs::read(root.join(ENTRY)).unwrap();
        let mut daemon = Daemon::start(root);
        lock(root, modifier, "handle_result", 1, 0);
        let mut plan = read_json(&root.join(PLAN));
        plan["operations"][0]["session_id"] = json!(adder);
        plan["operations"][1]["session_id"] = json!(modifier);
        for (n, name) in ["z-last", "a-first"].iter().enumerate() {
            let path = format!("patches/{name}.json");
            fs::rename(
                root.join(plan["operations"][n]["patch"].as_str().unwrap()),
                root.join(&path),
            )
            .unwrap();
            plan["operations"][n]["patch"] = json!(path);
            plan["operations"][n]["operation_id"] = json!(name);
        }
        write_json(&root.join(PLAN), &plan);
        let check = |daemon: &mut Daemon, code| {
            let result = session(root, &["merge", PLAN, "--now-ms", "3"], code);
            assert_eq!(
                result,
                session(root, &["merge", PLAN, "--now-ms", "3"], code)
            );
            assert_eq!(
                result,
                daemon.rpc("session.merge", json!({"now_ms":3,"plan":PLAN}))
            );
            assert_eq!(fs::read(root.join(ENTRY)).unwrap(), src);
            result
        };
        let result = check(&mut daemon, 0);
        assert_eq!(result["operations"][0]["operation_id"], "z-last");
        assert_eq!(result["operations"][1]["operation_id"], "a-first");
        plan["operations"].as_array_mut().unwrap().reverse();
        write_json(&root.join(PLAN), &plan);
        let err = &check(&mut daemon, 1)["conflicts"][0];
        assert_eq!(err["operation_ids"][0], "a-first");
        assert!(
            err["message"].as_str().unwrap().contains("abs_error"),
            "{err}"
        );
        fs::write(root.join("patches/z-last.json"), "{}").unwrap();
        assert_eq!(
            check(&mut daemon, 1)["conflicts"][0]["kind"],
            "patch_document"
        );
    }
}

fn race(root: &Path, requests: &[Vec<String>]) -> Vec<Value> {
    use std::io::Read;
    use std::time::{Duration, Instant};
    let barrier = std::sync::Barrier::new(requests.len());
    let compiler = support::liyana();
    std::thread::scope(|scope| {
        let handles: Vec<_> = requests
            .iter()
            .map(|args| {
                let barrier = &barrier;
                scope.spawn(support::corpus::in_new_thread(move || {
                    barrier.wait();
                    let mut child = Command::new(compiler)
                        .current_dir(root)
                        .args(args)
                        .arg("--json")
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    let mut stream = child.stdout.take().unwrap();
                    let reader = std::thread::spawn(move || {
                        let mut bytes = Vec::new();
                        stream.read_to_end(&mut bytes).unwrap();
                        bytes
                    });
                    let started = Instant::now();
                    let status = loop {
                        if let Some(status) = child.try_wait().unwrap() {
                            break status;
                        }
                        if started.elapsed() > Duration::from_secs(45) {
                            let _ = child.kill();
                            let _ = child.wait();
                            panic!("timeout: {args:?}");
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    };
                    let bytes = reader.join().unwrap();
                    let json: Value = serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                        panic!("{args:?} {err}: {}", String::from_utf8_lossy(&bytes))
                    });
                    assert_eq!(
                        status.code(),
                        Some(i32::from(json["ok"] == false)),
                        "{json}"
                    );
                    json
                }))
            })
            .collect();
        handles
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    })
}

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|s| s.to_string()).collect()
}

fn copy_tree(src: &Path, dest: &Path) {
    fs::create_dir_all(dest).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let to = dest.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), &to).unwrap();
        }
    }
}

#[test]
fn concurrent_checkpoint_creators_publish_distinct_restorable_snapshots() {
    let dir = fixture();
    let root = dir.path();
    let checkpoints = root.join(".liyana-checkpoints");
    let source = fs::read(root.join(ENTRY)).unwrap();
    for n in 0..50 {
        fs::write(
            root.join(format!("src/helper{n}.liy")),
            format!("module demo.helper{n};\nfn helper{n}() -> Int {{ {n} }}\n"),
        )
        .unwrap();
    }
    let first = cli(root, &["checkpoint", "create"], 0);
    let mut ids =
        std::collections::BTreeSet::from([first["checkpoint"]["id"].as_str().unwrap().to_owned()]);
    for round in 1..=2 {
        for result in race(root, &vec![args(&["checkpoint", "create"]); 6]) {
            let id = result["checkpoint"]["id"].as_str().unwrap().to_owned();
            assert!(ids.insert(id.clone()));
            assert_eq!(
                first["checkpoint"]["digest"],
                result["checkpoint"]["digest"]
            );
            let snapshot = tempdir().unwrap();
            let sub = Path::new(".liyana-checkpoints").join(&id);
            copy_tree(&root.join(&sub), &snapshot.path().join(&sub));
            cli(snapshot.path(), &["checkpoint", "restore", &id], 0);
            assert_eq!(fs::read(snapshot.path().join(ENTRY)).unwrap(), source);
            let diff = cli(snapshot.path(), &["checkpoint", "diff", &id], 0);
            let files = diff["files"].as_array().unwrap();
            assert_eq!(files.len(), 52);
            assert!(files
                .iter()
                .all(|file| file["status"] == "unchanged"
                    && file["old_sha256"] == file["new_sha256"]));
        }
        let listing = cli(root, &["checkpoint", "list"], 0);
        let listed = listing["checkpoints"].as_array().unwrap();
        assert_eq!(listed.len(), 1 + 6 * round);
        assert_eq!(listed[0], first["checkpoint"]);
        assert!(listed
            .iter()
            .all(|meta| ids.contains(meta["id"].as_str().unwrap())));
        assert!(fs::read_dir(&checkpoints).unwrap().all(|f| !f
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".tmp-create")));
    }
}

fn modern(root: &Path, args: &[&str], code: i32) -> Value {
    let response = session(root, &[&["--protocol", "1.2"][..], args].concat(), code);
    assert_eq!(response["protocol_version"], "1.2");
    schema(&response);
    response
}

#[test]
fn incomplete_indexes_block_strict_requests_and_recover_without_restart() {
    let dir = fixture();
    let root = dir.path();
    create(root);
    let b = create(root);
    let mut daemon = Daemon::start(root);
    let path = root.join("src/other.liy");
    for bytes in [&b"module demo.other;\nfn handle_result("[..], &[0xff, 0xff]] {
        let original = fs::read(root.join(STATE)).unwrap();
        fs::write(&path, bytes).unwrap();
        let mut params =
            json!({"session_id":b,"target":["handle_result"],"protocol":"1.2","strict":true});
        let err = daemon.rpc("session.lock.acquire", params.clone());
        assert_eq!(err["error"]["kind"], "symbol_index_partial");
        assert_eq!(
            err,
            modern(
                root,
                &["lock", "acquire", &b, "--for", "handle_result", "--strict"],
                1
            )
        );
        assert_eq!(fs::read(root.join(STATE)).unwrap(), original);
        let status = &err["error"]["details"]["index"];
        assert_eq!(status["complete"], false);
        assert_eq!(status["skipped_files"][0]["file"], "src/other.liy");
        assert!(!status["skipped_files"][0]["codes"]
            .as_array()
            .unwrap()
            .is_empty());
        for command in ["conflicts", "merge"] {
            assert_eq!(err, modern(root, &[command, PLAN, "--strict"], 1));
            assert_eq!(
                err,
                daemon.rpc(
                    &format!("session.{command}"),
                    json!({"plan":PLAN,"strict":true})
                )
            );
        }
        params["strict"] = json!(false);
        let warning = daemon.rpc("session.lock.acquire", params);
        assert_eq!(warning["ok"], true);
        schema(&warning);
        assert_eq!(warning["index"], *status);
        assert_eq!(modern(root, &["conflicts", PLAN], 0)["index"], *status);
        assert_eq!(daemon.rpc("session.lock.release",json!({"session_id":b,"handle":warning["lock"]["handle"],"generation":warning["lock"]["generation"]}))["ok"],true);
    }
    fs::write(
        &path,
        "module demo.other;\nfn handle_result() -> Int { 2 }\n",
    )
    .unwrap();
    let ambiguous = modern(
        root,
        &["lock", "acquire", &b, "--for", "handle_result", "--strict"],
        1,
    );
    assert_eq!(ambiguous["error"]["kind"], "ambiguous_symbol");
    assert_eq!(
        ambiguous["error"]["details"]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let grant = daemon.rpc(
        "session.lock.acquire",
        json!({"session_id":b,"target":["demo.session.handle_result"],"strict":true}),
    );
    assert_eq!(grant["index"], json!({"complete":true,"skipped_files":[]}));
    assert_eq!(grant["ok"], true);
    fs::remove_file(path).unwrap();
    assert_eq!(
        daemon.rpc("session.merge", json!({"plan":PLAN,"strict":true}))["valid"],
        true
    );
}

#[test]
fn versioned_session_conflicts_preserve_patch_causes_and_transport_errors() {
    let dir = fixture();
    let root = dir.path();
    let contract = cli(root, &["contract", "--accept-version", "1.2"], 0);
    assert_eq!(contract["protocol"]["selected_version"], "1.2");
    let advertised = &contract["schemas"]["session"]["newer_versions"]["1.2"];
    assert_eq!(
        advertised,
        "docs/agent-tooling/schemas/session-response-1.2.schema.json"
    );
    let commands = contract["commands"].as_array().unwrap();
    let flags = commands
        .iter()
        .find(|item| item["name"] == "session")
        .unwrap()["stable_flags"]
        .as_array()
        .unwrap();
    for flag in [
        "subcommands:create,list,lock,conflicts,merge",
        "subcommands:close,plan,apply,recover,activity,handover",
        "lock acquire-many --for",
        "lock renew --generation",
        "plan --groups",
        "apply --receipt",
        "activity --after",
        "handover --request-id",
    ] {
        assert!(flags.contains(&json!(flag)), "{flag}");
    }
    let a = create(root);
    let b = create(root);
    let mut daemon = Daemon::start(root);
    let invalid = daemon.request(
        "session.lock.acquire",
        json!({"protocol":"1.2","session_id":b,"target":42}),
    );
    assert_eq!(invalid["error"]["code"], -32602);
    for invalid in [
        json!({"protocol":"1.2","session_id":b,"handle":"lost"}),
        json!({"protocol":"1.2","session_id":b,"handle":"lost","generation":1,"target":["main"]}),
        json!({"protocol":"1.2","session_id":b}),
    ] {
        let reply = daemon.request("session.lock.release", invalid);
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
    let unavailable = modern(root, &["list", "--project", "missing"], 1);
    assert_eq!(unavailable["error"]["kind"], "project_unavailable");
    assert_eq!(
        unavailable,
        daemon.rpc(
            "session.list",
            json!({"protocol":"1.2","project":"missing"})
        )
    );
    let unknown = modern(
        root,
        &["lock", "acquire", "does-not-exist", "--for", "main"],
        1,
    );
    assert_eq!(unknown["error"]["kind"], "unknown_session");
    assert_eq!(
        unknown,
        daemon.rpc(
            "session.lock.acquire",
            json!({"protocol":"1.2","session_id":"does-not-exist","target":["main"]})
        )
    );
    assert_eq!(
        session(root, &["lock", "acquire", "missing", "--for", "main"], 1)["error"]["kind"],
        "unknown_session"
    );
    let missing = modern(root, &["conflicts", PLAN], 1);
    assert_eq!(missing["conflicts"][0]["cause"]["recovery"], "reacquire");
    lock(root, &a, "handle_result", 100, 0);
    let denied = modern(
        root,
        &[
            "lock",
            "acquire",
            &b,
            "--for",
            "handle_result",
            "--now-ms",
            "200",
        ],
        1,
    );
    assert_eq!(denied["error"]["recovery"], "wait");
    assert_eq!(denied["error"]["details"]["owner"], a);
    let foreign = modern(root, &["merge", PLAN, "--now-ms", "200"], 1);
    assert_eq!(
        foreign["conflicts"][0]["cause"]["details"]["expires_ms"],
        30_100
    );
    let patch = "patches/valid_add.json";
    let preview = cli(root, &["patch", "--preview", patch, "--protocol", "1.1"], 0);
    let mut doc = read_json(&root.join(patch));
    doc["receipt"] = preview["receipt"].clone();
    write_json(&root.join(patch), &doc);
    let text = fs::read_to_string(root.join(ENTRY)).unwrap() + "\n// new revision\n";
    fs::write(root.join(ENTRY), &text).unwrap();
    lock(root, &b, "handle_result", 31_000, 0);
    for method in ["conflicts", "merge"] {
        let result = modern(root, &[method, PLAN, "--now-ms", "31001"], 1);
        assert_eq!(
            result,
            daemon.rpc(
                &format!("session.{method}"),
                json!({"protocol":"1.2","plan":PLAN,"now_ms":31001})
            )
        );
        let conflict = &result["conflicts"][0];
        assert_eq!(conflict["operation_ids"][0], "op-valid-add");
        assert!(conflict["patches"][0].as_str().unwrap().ends_with(patch));
        assert_eq!(conflict["cause"]["recovery"], "preview_again");
        let detail = &conflict["cause"]["details"];
        assert_eq!(detail["reason"], "files_changed");
        assert_eq!(detail["kind"], "receipt");
        assert!(detail["operation_index"].is_number());
        assert!(detail["paths"][0].as_str().unwrap().ends_with(ENTRY));
        let legacy = session(root, &[method, PLAN, "--now-ms", "31001"], 1);
        assert!(legacy["conflicts"][0].get("cause").is_none());
        schema(&legacy);
    }
    assert_eq!(fs::read_to_string(root.join(ENTRY)).unwrap(), text);
}

fn acquire(root: &Path, id: &str, name: &str, now: u64, duration: u64) -> Value {
    modern(
        root,
        &[
            "lock",
            "acquire",
            id,
            "--for",
            name,
            "--now-ms",
            &now.to_string(),
            "--lease-ms",
            &duration.to_string(),
        ],
        0,
    )["lock"]
        .clone()
}

fn by_handle(id: &str, grant: &Value, now: u64) -> Value {
    json!({"session_id":id,"handle":grant["handle"],"generation":grant["generation"],"now_ms":now,"protocol":"1.2"})
}

#[test]
fn renewal_fences_delayed_requests_even_for_the_same_owner_after_restart() {
    let dir = fixture();
    let root = dir.path();
    let a = create(root);
    let b = create(root);
    let grant = acquire(root, &a, "main", 1, 8);
    let handle = grant["handle"].as_str().unwrap();
    let generation = grant["generation"].to_string();
    let mut daemon = Daemon::start(root);
    let initial = fs::read(root.join(STATE)).unwrap();
    for (owner, now, ms, kind) in [
        (&b, 3, 20, "lock_ownership"),
        (&a, 9, 2, "lock_expired"),
        (&a, 3, 0, "invalid_duration"),
        (&a, 3, u64::MAX, "invalid_duration"),
    ] {
        let mut params = by_handle(owner, &grant, now);
        params["lease_ms"] = json!(ms);
        let result = daemon.rpc("session.lock.renew", params);
        schema(&result);
        assert_eq!(result["error"]["kind"], kind);
        assert_eq!(fs::read(root.join(STATE)).unwrap(), initial);
    }
    let renew = args(&[
        "session",
        "lock",
        "renew",
        &a,
        "--handle",
        handle,
        "--generation",
        &generation,
        "--now-ms",
        "4",
        "--lease-ms",
        "25",
    ]);
    let competing = race(root, &[renew.clone(), renew]);
    assert_eq!(competing.iter().filter(|r| r["ok"] == true).count(), 1);
    let live = &competing.iter().find(|r| r["ok"] == true).unwrap()["lock"];
    assert_eq!(live["expires_ms"], 29);
    assert_eq!(live["handle"], handle);
    assert_ne!(live["generation"], grant["generation"]);
    drop(daemon);
    let mut daemon = Daemon::start(root);
    let current = fs::read(root.join(STATE)).unwrap();
    for method in ["session.lock.release", "session.lock.renew"] {
        let result = daemon.rpc(method, by_handle(&a, &grant, 5));
        assert_eq!(result["error"]["kind"], "stale_generation");
    }
    assert_eq!(
        modern(
            root,
            &["lock", "release", &a, "--for", "main", "--now-ms", "6"],
            1
        )["error"]["kind"],
        "generation_required"
    );
    assert_eq!(fs::read(root.join(STATE)).unwrap(), current);
    let entry = root.join(ENTRY);
    let source = fs::read_to_string(&entry).unwrap();
    fs::write(&entry, source.replace("fn main", "fn renamed")).unwrap();
    assert_eq!(
        daemon.rpc("session.lock.release", by_handle(&a, live, 6))["ok"],
        true
    );
    fs::write(&entry, &source).unwrap();
    let again = acquire(root, &a, "main", 7, 3);
    assert_ne!(again["handle"], handle);
    assert_eq!(
        daemon.rpc("session.lock.release", by_handle(&a, live, 8))["error"]["kind"],
        "unknown_handle"
    );
    let reclaimed = acquire(root, &b, "main", 10, 20);
    assert_eq!(
        daemon.rpc("session.lock.renew", by_handle(&a, &again, 11))["error"]["kind"],
        "unknown_handle"
    );
    fs::remove_file(entry).unwrap();
    assert_eq!(
        daemon.rpc("session.lock.release", by_handle(&b, &reclaimed, 12))["ok"],
        true
    );
}

#[test]
fn close_is_idempotent_and_releases_only_the_owner() {
    let dir = fixture();
    let root = dir.path();
    let a = create(root);
    let b = create(root);
    acquire(root, &a, "main", 1, 10);
    acquire(root, &b, "handle_result", 1, 10);
    acquire(root, &b, "helper_status", 1, 10);
    let closed = modern(root, &["close", &b, "--now-ms", "2"], 0);
    assert_eq!(closed["released"], 2);
    let mut daemon = Daemon::start(root);
    let state = fs::read(root.join(STATE)).unwrap();
    let again = daemon.rpc("session.close", json!({"session_id":b,"now_ms":4}));
    assert_eq!(again["already_closed"], true);
    assert_eq!(again["closed_ms"], 2);
    let list = modern(root, &["list", "--now-ms", "5"], 0);
    assert_eq!(list["locks"].as_array().unwrap().len(), 1);
    assert_eq!(list["locks"][0]["session_id"], a);
    assert_eq!(list["sessions"][1]["closed_ms"], 2);
    assert_eq!(
        modern(root, &["lock", "acquire", &b, "--for", "helper_status"], 1)["error"]["kind"],
        "closed_session"
    );
    for method in ["conflicts", "merge"] {
        let response = modern(root, &[method, PLAN, "--now-ms", "5"], 1);
        assert_eq!(response["conflicts"][0]["kind"], "closed_session");
    }
    assert_eq!(fs::read(root.join(STATE)).unwrap(), state);
    schema(&session(root, &["list"], 0));
}

#[test]
fn batch_acquisition_reports_all_blockers_and_never_extends_a_live_grant() {
    let dir = fixture();
    let root = dir.path();
    let a = create(root);
    let b = create(root);
    let mut daemon = Daemon::start(root);
    let held = acquire(root, &a, "handle_result", 10, 20);
    let req = [
        "lock",
        "acquire-many",
        &a,
        "--for",
        "fn demo.session.handle_result",
        "--for",
        "main",
        "--for",
        "handle_result",
        "--now-ms",
        "11",
        "--lease-ms",
        "19",
    ];
    let result = modern(root, &req, 0);
    assert_eq!(result["locks"].as_array().unwrap().len(), 2);
    assert!(result["locks"].as_array().unwrap().contains(&held));
    let before = fs::read(root.join(STATE)).unwrap();
    let params = json!({"session_id":a,"targets":["main","handle_result"],"now_ms":12,"lease_ms":1000,"if_revision":result["revision"]});
    assert_eq!(daemon.rpc("session.lock.acquire_many", params), result);
    assert_eq!(
        modern(root, &["lock", "acquire-many", &a], 1)["error"]["kind"],
        "empty_targets"
    );
    assert_eq!(
        daemon.rpc(
            "session.lock.acquire_many",
            json!({"session_id":a,"targets":[]})
        )["error"]["kind"],
        "empty_targets"
    );
    fs::write(
        root.join("src/another.liy"),
        "module demo.other;\nfn main() -> Int { 8 }\n",
    )
    .unwrap();
    let rev = result["revision"].as_str().unwrap();
    let denied = modern(
        root,
        &[
            "lock",
            "acquire-many",
            &b,
            "--for",
            "helper_status",
            "--for",
            "main",
            "--for",
            "unknown",
            "--for",
            "demo.session.main",
            "--for",
            "handle_result",
            "--if-revision",
            rev,
            "--now-ms",
            "29",
        ],
        1,
    );
    assert_eq!(
        denied,
        daemon.rpc(
            "session.lock.acquire_many",
            json!({"session_id":b,
        "targets":["handle_result","demo.session.main","unknown","main","helper_status"],
        "now_ms":29,"if_revision":rev})
        )
    );
    let kinds: Vec<_> = denied["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "ambiguous_symbol",
            "unknown_symbol",
            "stale_revision",
            "lock_ownership",
            "lock_ownership"
        ]
    );
    assert_eq!(denied["locks"], json!([]));
    assert_eq!(fs::read(root.join(STATE)).unwrap(), before);
    let transferred = daemon.rpc(
        "session.lock.acquire_many",
        json!({"session_id":b,
        "targets":["handle_result","demo.session.main","helper_status"],"now_ms":30}),
    );
    schema(&transferred);
    let grants = transferred["locks"].as_array().unwrap();
    assert_eq!(grants.len(), 3);
    assert!(grants.iter().all(|l| l["session_id"] == b
        && l["handle"] != held["handle"]
        && l["generation"].as_u64().unwrap() > held["generation"].as_u64().unwrap()));
}

#[test]
fn intersecting_and_disjoint_batches_never_split_or_deadlock() {
    for disjoint in [false, true] {
        for _ in 0..3 {
            let dir = fixture();
            let root = dir.path();
            let a = create(root);
            let b = create(root);
            let request = |id: &str, one: &str, two: &str| {
                args(&[
                    "session",
                    "lock",
                    "acquire-many",
                    id,
                    "--for",
                    one,
                    "--for",
                    two,
                ])
            };
            let results = race(
                root,
                &[
                    request(&a, "main", "handle_result"),
                    if disjoint {
                        request(&b, "default_config", "helper_status")
                    } else {
                        request(&b, "handle_result", "main")
                    },
                ],
            );
            let current = modern(root, &["list"], 0);
            let grants = current["locks"].as_array().unwrap();
            assert_eq!(grants.len(), if disjoint { 4 } else { 2 });
            for r in &results {
                schema(r);
                let owned: Vec<_> = grants
                    .iter()
                    .filter(|l| l["session_id"] == r["session_id"])
                    .collect();
                assert_eq!(owned.len(), if r["ok"] == true { 2 } else { 0 });
                assert_eq!(json!(owned), r["locks"]);
            }
        }
    }
}

fn body_edit(name: &str, value: &str) -> Value {
    json!({"operations":[{"kind":"replace_function_body","target_file":ENTRY,"target_function":name,"new_body":value}]})
}

fn operation(owner: &str, id: &str, path: &str) -> Value {
    json!({"session_id":owner,"operation_id":id,"patch":path})
}

fn ordered_checks(root: &Path, daemon: &mut Daemon, plan: &Value, code: i32) -> Value {
    let src = fs::read(root.join(ENTRY)).unwrap();
    let state = fs::read(root.join(STATE)).unwrap();
    write_json(&root.join(PLAN), plan);
    let check = |daemon: &mut Daemon, cmd: &str| {
        let result = modern(root, &[cmd, PLAN, "--now-ms", "200"], code);
        assert_eq!(
            result,
            daemon.rpc(
                &format!("session.{cmd}"),
                json!({"protocol":"1.2","plan":PLAN,"now_ms":200})
            )
        );
        result
    };
    let pre = check(daemon, "conflicts");
    let merged = check(daemon, "merge");
    assert_eq!(pre["operations"], merged["operations"]);
    assert_eq!(pre["conflicts"], merged["conflicts"]);
    assert_eq!(src, fs::read(root.join(ENTRY)).unwrap());
    assert_eq!(state, fs::read(root.join(STATE)).unwrap());
    merged
}

#[test]
fn pending_creations_with_both_source_endings_conflict_before_validation() {
    let dir = fixture();
    let root = dir.path();
    let mut daemon = Daemon::start(root);
    let mut entries = Vec::new();
    for suffix in ["aic", "liy"] {
        let patch = format!("new-{suffix}.json");
        write_json(
            &root.join(&patch),
            &json!({"operations":[{
                "kind":"create_file", "target_file":format!("src/feature.{suffix}"),
                "content":"module demo.feature;\nfn feature() -> Int { 2 }\n"
            }]}),
        );
        entries.push(operation(&create(root), suffix, &patch));
    }
    for suffix in ["aic", "liy"] {
        let plan = json!({"protocol_version":"1.2","operations":entries});
        let merged = ordered_checks(root, &mut daemon, &plan, 1);
        let check = modern(root, &["conflicts", PLAN, "--overlap-only"], 1);
        assert_eq!(check["conflicts"], merged["conflicts"]);
        assert_eq!(check["conflicts"][0]["kind"], "symbol_overlap");
        assert_eq!(
            check["conflicts"][0]["symbol"]["file"],
            format!("src/feature.{suffix}")
        );
        let review = modern(root, &["plan", PLAN, "--groups"], 1);
        assert_eq!(review["suggestions"]["groups"], json!([]));
        assert_eq!(
            review["suggestions"]["blockers"][0]["kind"],
            "duplicate_declaration"
        );
        assert!(!root.join(format!("src/feature.{suffix}")).exists());
        entries.reverse();
    }
}

#[test]
fn delivery_identity_includes_targets_text_and_preconditions_but_not_patch_paths() {
    let dir = fixture();
    let root = dir.path();
    let a = create(root);
    let b = create(root);
    let mut daemon = Daemon::start(root);
    acquire(root, &a, "handle_result", 10, 500);
    acquire(root, &b, "main", 10, 500);
    let edit = body_edit("handle_result", "11");
    write_json(&root.join("one.json"), &edit);
    fs::write(root.join("retry.json"), r#"{"operations":[{"target_function":"handle_result","new_body":"11","target_file":"src/main.liy","kind":"replace_function_body"}]}"#).unwrap();
    let mut plan = json!({"protocol_version":"1.2","operations":[operation(&a,"edit","one.json"),operation(&a,"edit","retry.json")]});
    let once = ordered_checks(root, &mut daemon, &plan, 0);
    assert_eq!(once["operations"].as_array().unwrap().len(), 1);
    assert_eq!(once["operations"][0]["depends_on"], json!([]));
    let mut guarded = edit.clone();
    guarded["receipt"] = cli(
        root,
        &["patch", "--preview", "one.json", "--protocol", "1.1"],
        0,
    )["receipt"]
        .clone();
    for revised in [
        guarded,
        body_edit("main", "11"),
        body_edit("handle_result", "22"),
    ] {
        write_json(&root.join("retry.json"), &revised);
        let rejected = ordered_checks(root, &mut daemon, &plan, 1);
        let conflict = &rejected["conflicts"][0];
        assert_eq!(conflict["kind"], "operation_reuse");
        let entries = &conflict["cause"]["details"]["entries"];
        assert_eq!(entries[0]["index"], 0);
        assert_eq!(entries[1]["index"], 1);
        assert_ne!(entries[0]["fingerprint"], entries[1]["fingerprint"]);
    }
    plan["operations"][1]["operation_id"] = json!("second");
    assert_eq!(
        ordered_checks(root, &mut daemon, &plan, 1)["conflicts"][0]["kind"],
        "sequence_required"
    );
    plan["operations"][1]["depends_on"] = json!(["edit"]);
    assert_eq!(
        ordered_checks(root, &mut daemon, &plan, 0)["operations"][1]["depends_on"][0]["session_id"],
        a
    );
    plan["operations"][1]["session_id"] = json!(b);
    let contested = ordered_checks(root, &mut daemon, &plan, 1);
    let kinds: Vec<_> = contested["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["lock_ownership", "symbol_overlap"]);
    plan["operations"][1] = operation(&b, "edit", "retry.json");
    write_json(&root.join("retry.json"), &body_edit("main", "12"));
    assert_eq!(
        ordered_checks(root, &mut daemon, &plan, 0)["operations"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    plan["operations"].as_array_mut().unwrap().push(
        json!({"session_id":a,"operation_id":"next","patch":"one.json","depends_on":["edit"]}),
    );
    let bad = ordered_checks(root, &mut daemon, &plan, 1);
    assert_eq!(bad["conflicts"][0]["kind"], "ambiguous_dependency");
    assert_eq!(
        bad["conflicts"][0]["cause"]["details"]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    plan["operations"][2]["depends_on"] = json!([{"session_id":a,"operation_id":"edit"}]);
    ordered_checks(root, &mut daemon, &plan, 0);
}

#[test]
fn dependency_examples_order_a_caller_before_validation_and_reject_bad_graphs() {
    let location = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/e7/session_protocol/plans");
    for swap in [false, true] {
        let dir = fixture();
        let root = dir.path();
        let first = create(root);
        let second = create(root);
        let mut daemon = Daemon::start(root);
        let (adder, caller) = if swap {
            (&second, &first)
        } else {
            (&first, &second)
        };
        acquire(root, caller, "handle_result", 10, 500);
        let mut valid = read_json(&location.join("dependencies.json"));
        let mut cycle = read_json(&location.join("cycle.json"));
        for doc in [&mut valid, &mut cycle] {
            doc["operations"][0]["session_id"] = json!(caller);
            doc["operations"][0]["depends_on"][0]["session_id"] = json!(adder);
            doc["operations"][1]["session_id"] = json!(adder);
        }
        let result = ordered_checks(root, &mut daemon, &valid, 0);
        assert_eq!(result["operations"][0]["operation_id"], "helper");
        assert_eq!(result["operations"][1]["operation_id"], "caller");
        let denied = ordered_checks(root, &mut daemon, &cycle, 1);
        assert_eq!(denied["conflicts"][0]["kind"], "dependency_cycle");
        let chain = &denied["conflicts"][0]["cause"]["details"]["chain"];
        assert_eq!(chain[0], chain[2]);
        assert_eq!(chain[1]["operation_id"], "helper");
        for (id, kind) in [
            ("typo", "missing_dependency"),
            ("caller", "self_dependency"),
        ] {
            let mut malformed = valid.clone();
            malformed["operations"][0]["depends_on"] = json!([id]);
            let err = ordered_checks(root, &mut daemon, &malformed, 1);
            assert_eq!(err["conflicts"][0]["kind"], kind);
            assert_eq!(err["conflicts"][0]["cause"]["details"]["chain"][1], id);
        }
        // Correcting the graph on the same daemon reproduces the original
        // review, without restarting a client or reacquiring any lease.
        let repaired = ordered_checks(root, &mut daemon, &valid, 0);
        assert_eq!(repaired, result);
        // A valid dependency never bypasses an invalid intermediate document.
        let mut doc = read_json(&root.join("patches/valid_add.json"));
        doc["operations"][0]["function"]["body"] = json!("no_such_function(0)");
        write_json(&root.join("patches/valid_add.json"), &doc);
        write_json(&root.join(PLAN), &valid);
        let failed = modern(root, &["merge", PLAN, "--now-ms", "200"], 1);
        assert_eq!(failed["conflicts"][0]["operation_ids"][0], "helper");
        assert_eq!(failed["conflicts"][0]["cause"]["kind"], "patch_conflict");
    }
}

#[test]
fn a_diamond_uses_first_delivery_order_for_newly_ready_branches() {
    let dir = fixture();
    let root = dir.path();
    let a = create(root);
    let mut daemon = Daemon::start(root);
    let mut entries = vec![];
    for (id, deps) in [
        ("join", vec!["left", "right"]),
        ("right", vec!["base"]),
        ("left", vec!["base"]),
        ("base", vec![]),
        ("independent", vec![]),
    ] {
        let path = format!("{id}.json");
        let mut patch = read_json(&root.join("patches/valid_add.json"));
        patch["operations"][0]["function"]["name"] = json!(id);
        write_json(&root.join(&path), &patch);
        entries.push(json!({"session_id":a,"operation_id":id,"patch":path,"depends_on":deps}));
    }
    entries.push(entries[1].clone());
    let valid = json!({"protocol_version":"1.2","operations":entries});
    let result = ordered_checks(root, &mut daemon, &valid, 0);
    let ids: Vec<_> = result["operations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|op| op["operation_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["base", "right", "left", "join", "independent"]);
    let mut bad = valid.clone();
    bad["operations"][5]["depends_on"] = json!([]);
    assert_eq!(
        ordered_checks(root, &mut daemon, &bad, 1)["conflicts"][0]["kind"],
        "operation_reuse"
    );
    bad.as_object_mut().unwrap().remove("protocol_version");
    write_json(&root.join(PLAN), &bad);
    assert_eq!(
        modern(root, &["merge", PLAN], 1)["error"]["kind"],
        "plan_version"
    );
}

const ADDED: &str = "src/demo/extra.liy";

fn combined_fixture() -> TempDir {
    let dir = tempdir().unwrap();
    let root = dir.path().join("app");
    copy_fixture(&root);
    let other = dir.path().join("util/src");
    fs::create_dir_all(&other).unwrap();
    fs::write(
        dir.path().join("util/liyana.toml"),
        "[package]\nname = \"util\"\nmain = \"src/main.liy\"\n",
    )
    .unwrap();
    fs::write(
        other.join("main.liy"),
        "module util.main;\npub fn twice(v: Int) -> Int { v + v }\n",
    )
    .unwrap();
    let manifest = fs::read_to_string(root.join(MANIFEST)).unwrap()
        + "\n[dependencies]\nutil = { path = \"../util\" }\n";
    fs::write(root.join(MANIFEST), manifest).unwrap();
    let author = create(&root);
    let caller = create(&root);
    acquire(&root, &caller, "handle_result", 10, 1000);
    let mut plan = read_json(&root.join(PLAN));
    plan["protocol_version"] = json!("1.2");
    plan["operations"][0]["session_id"] = json!(author);
    plan["operations"][1]["session_id"] = json!(caller);
    plan["operations"][1]["depends_on"] = json!(["op-valid-add"]);
    plan["operations"].as_array_mut().unwrap().reverse();
    let extra = json!({"operations":[{
        "kind":"create_file","target_file":ADDED,
        "content":"module demo.extra;\nimport util.main;\nfn adjusted(n: Int) -> Int {\n    twice(n)\n}\n"
    }]});
    write_json(&root.join("extra.json"), &extra);
    plan["operations"]
        .as_array_mut()
        .unwrap()
        .push(operation(&author, "add-file", "extra.json"));
    write_json(&root.join(PLAN), &plan);
    dir
}

fn review(root: &Path, now: u64, code: i32) -> Value {
    modern(root, &["plan", PLAN, "--now-ms", &now.to_string()], code)
}

#[test]
fn combined_receipts_bind_checked_dependencies_absences_edits_and_lease_generations() {
    let dir = combined_fixture();
    let root = &dir.path().join("app");
    let mut daemon = Daemon::start(root);
    let context = cli(
        root,
        &[
            "context",
            "--project",
            ".",
            "--for",
            "function",
            "handle_result",
            "--protocol",
            "1.1",
        ],
        0,
    );
    let mut plan = read_json(&root.join(PLAN));
    assert!(context["revision"].is_string(), "{context}");
    let absolute = cli(
        root,
        &[
            "context",
            "--project",
            root.to_str().unwrap(),
            "--for",
            "function",
            "handle_result",
            "--protocol",
            "1.1",
        ],
        0,
    );
    assert_eq!(absolute["revision"], context["revision"]);
    plan["context_revision"] = context["revision"].clone();
    write_json(&root.join(PLAN), &plan);
    let state = fs::read(root.join(STATE)).unwrap();
    let source = fs::read(root.join(ENTRY)).unwrap();
    let checked = review(root, 200, 0);
    assert_eq!(checked, review(root, 201, 0));
    assert_eq!(
        checked,
        daemon.rpc("session.plan", json!({"plan":PLAN,"now_ms":200}))
    );
    assert_eq!(checked["valid"], true);
    assert_eq!(checked["context_revision"], context["revision"]);
    assert_eq!(checked["merged_files"], json!([ADDED, ENTRY]));
    assert_eq!(checked["operations"][0]["operation_id"], "op-valid-add");
    assert_eq!(checked["edits"][0]["file"], ENTRY);
    assert!(checked["edits"][0]["after"]
        .as_str()
        .unwrap()
        .contains("abs_error"));
    assert_eq!(
        checked["edits"][1]["key"]["operation_id"],
        "op-valid-modify"
    );
    assert_eq!(checked["edits"][1]["file"], ENTRY);
    let receipt = &checked["receipt"];
    assert_eq!(receipt["inputs"].get(ADDED), Some(&Value::Null));
    assert!(receipt["outputs"][ADDED].is_string());
    assert!(receipt["outputs"][ENTRY].is_string());
    assert_eq!(receipt["leases"].as_array().unwrap().len(), 1);
    let util = dir.path().join("util/src/main.liy");
    let canonical = fs::canonicalize(&util).unwrap();
    assert!(
        receipt["inputs"][canonical.to_str().unwrap()].is_string(),
        "{receipt}"
    );
    let changed =
        fs::read_to_string(&util).unwrap() + "\n// change only a dependency of the candidate\n";
    fs::write(&util, changed).unwrap();
    let next = review(root, 202, 0);
    assert_ne!(next["revision"], checked["revision"]);
    assert_eq!(next["context_revision"], checked["context_revision"]);
    assert_eq!(next["edits"], checked["edits"]);
    assert_eq!(fs::read(root.join(ENTRY)).unwrap(), source);
    assert!(!root.join(ADDED).exists());
    assert_eq!(fs::read(root.join(STATE)).unwrap(), state);
    let other = combined_fixture();
    let second = &other.path().join("app");
    write_json(&second.join(PLAN), &plan);
    let stale = review(second, 202, 1);
    assert_eq!(stale["conflicts"][0]["cause"]["kind"], "stale_context");
    assert!(stale.get("receipt").is_none());
    let grant = &receipt["leases"][0];
    let mut renewal = by_handle(grant["session_id"].as_str().unwrap(), grant, 203);
    renewal["lease_ms"] = json!(5000);
    assert_eq!(daemon.rpc("session.lock.renew", renewal)["ok"], true);
    let renewed = review(root, 204, 0);
    assert_ne!(next["revision"], renewed["revision"]);
    assert_ne!(next["receipt"]["leases"], renewed["receipt"]["leases"]);
}

#[test]
fn rejected_previews_have_no_receipt_and_never_publish_partial_work() {
    let dir = combined_fixture();
    let root = &dir.path().join("app");
    let original = fs::read(root.join(ENTRY)).unwrap();
    let plan = read_json(&root.join(PLAN));
    let rejected = |now: u64, kind: &str| {
        let result = review(root, now, 1);
        assert_eq!(result["valid"], false, "{result}");
        assert!(result.get("receipt").is_none());
        assert!(
            result["conflicts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["cause"]["kind"] == kind),
            "{result}"
        );
        assert_eq!(fs::read(root.join(ENTRY)).unwrap(), original);
        assert!(!root.join(ADDED).exists());
    };
    rejected(1010, "lock_expired");
    let bad = root.join("src/bad.liy");
    fs::write(&bad, "fn unfinished(").unwrap();
    rejected(200, "symbol_index_partial");
    fs::remove_file(bad).unwrap();
    let mut cycle = plan.clone();
    cycle["operations"][1]["depends_on"] = json!(["op-valid-modify"]);
    write_json(&root.join(PLAN), &cycle);
    rejected(200, "dependency_cycle");
    write_json(&root.join(PLAN), &plan);
    write_json(
        &root.join("patches/valid_modify.json"),
        &body_edit("handle_result", "unknown_function(x)"),
    );
    rejected(200, "patch_conflict");
    let escaped = json!({"operations":[{"kind":"create_file","target_file":"../util/src/extra.liy","content":"fn f() -> Int { 1 }"}]});
    write_json(&root.join("extra.json"), &escaped);
    rejected(200, "outside_project");
    assert!(!dir.path().join("util/src/extra.liy").exists());
}

const RECEIPT: &str = "receipt.json";
fn approval(root: &Path) -> Value {
    let review = review(root, 100, 0);
    write_json(&root.join(RECEIPT), &review["receipt"]);
    review
}

fn apply_plan(root: &Path, request: &str, now: u64, code: i32) -> Value {
    modern(
        root,
        &[
            "apply",
            PLAN,
            "--receipt",
            RECEIPT,
            "--request-id",
            request,
            "--now-ms",
            &now.to_string(),
        ],
        code,
    )
}

fn sha256(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

#[test]
fn apply_requires_review_and_replays_exactly_once_after_restart() {
    let dir = combined_fixture();
    let root = &dir.path().join("app");
    let before = fs::read(root.join(ENTRY)).unwrap();
    let state = fs::read(root.join(STATE)).unwrap();
    let review = approval(root);
    let receipt = &review["receipt"];
    let mut daemon = Daemon::start(root);
    assert_eq!(
        modern(root, &["apply", PLAN, "--request-id", "r1"], 1)["error"]["kind"],
        "missing_receipt"
    );
    write_json(&root.join(RECEIPT), &json!({}));
    assert_eq!(
        apply_plan(root, "r1", 101, 1)["error"]["kind"],
        "invalid_receipt"
    );
    for (field, kind) in [
        ("edits", "edits_changed"),
        ("compiler", "compiler_changed"),
        ("project_root", "other_project"),
    ] {
        let mut tampered = receipt.clone();
        tampered[field] = json!("changed");
        write_json(&root.join(RECEIPT), &tampered);
        let rejected = apply_plan(root, "r1", 101, 1);
        assert_eq!(rejected["error"]["kind"], kind);
        assert_eq!(
            rejected,
            daemon.rpc(
                "session.apply",
                json!({"plan":PLAN,"receipt":tampered,"request_id":"r1","now_ms":101})
            )
        );
    }
    let mut tampered = receipt.clone();
    tampered["outputs"][ENTRY] = json!("someone else's bytes");
    write_json(&root.join(RECEIPT), &tampered);
    assert_eq!(
        apply_plan(root, "r1", 101, 1)["error"]["kind"],
        "edits_changed"
    );
    write_json(&root.join(RECEIPT), receipt);
    let mut plan = read_json(&root.join(PLAN));
    plan["operations"].as_array_mut().unwrap().swap(1, 2);
    write_json(&root.join(PLAN), &plan);
    assert_eq!(
        apply_plan(root, "r1", 101, 1)["error"]["kind"],
        "operations_changed"
    );
    plan["operations"].as_array_mut().unwrap().swap(1, 2);
    write_json(&root.join(PLAN), &plan);
    assert_eq!(fs::read(root.join(ENTRY)).unwrap(), before);
    assert_eq!(fs::read(root.join(STATE)).unwrap(), state);
    assert!(!root.join(ADDED).exists());
    let params = json!({"plan":PLAN,"request_id":"r1","receipt":receipt,"now_ms":102});
    let approved = daemon.rpc("session.apply", params.clone());
    drop(daemon);
    schema(&approved);
    assert_eq!(approved["ok"], true, "{approved}");
    assert_eq!(approved["revision"], review["revision"]);
    assert_eq!(approved["published"], json!([ADDED, ENTRY]));
    for file in [ENTRY, ADDED] {
        assert_eq!(sha256(&root.join(file)), receipt["outputs"][file]);
    }
    let state = fs::read(root.join(STATE)).unwrap();
    let main = fs::read_to_string(root.join(ENTRY)).unwrap() + "\n// later independent change\n";
    fs::write(root.join(ENTRY), &main).unwrap();
    let modified = fs::metadata(root.join(ENTRY)).unwrap().modified().unwrap();
    let mut restarted = Daemon::start(root);
    assert_eq!(approved, restarted.rpc("session.apply", params));
    assert_eq!(approved, apply_plan(root, "r1", 12000, 0));
    assert_eq!(
        apply_plan(root, "r2", 103, 1)["error"]["kind"],
        "operation_published"
    );
    write_json(
        &root.join("patches/valid_modify.json"),
        &body_edit("handle_result", "42"),
    );
    assert_eq!(
        apply_plan(root, "r1", 103, 1)["error"]["kind"],
        "request_reuse"
    );
    assert_eq!(fs::read(root.join(STATE)).unwrap(), state);
    assert_eq!(fs::read_to_string(root.join(ENTRY)).unwrap(), main);
    assert_eq!(
        fs::metadata(root.join(ENTRY)).unwrap().modified().unwrap(),
        modified
    );
    assert_eq!(
        modern(root, &["recover"], 0),
        restarted.rpc("session.recover", json!({}))
    );
}

#[test]
fn apply_rechecks_dependency_absence_expiry_and_grant_generation() {
    let dir = combined_fixture();
    let root = &dir.path().join("app");
    let original = fs::read(root.join(ENTRY)).unwrap();
    let approved = approval(root);
    let reject = |now, expected: &str| {
        let state = fs::read(root.join(STATE)).unwrap();
        let denied = apply_plan(root, "request", now, 1);
        assert_eq!(denied["error"]["kind"], expected, "{denied}");
        assert_eq!(fs::read(root.join(STATE)).unwrap(), state);
        assert_eq!(fs::read(root.join(ENTRY)).unwrap(), original);
        denied
    };
    assert_eq!(
        reject(1010, "plan_rejected")["error"]["details"]["conflicts"][0]["cause"]["kind"],
        "lock_expired"
    );
    let util = dir.path().join("util/src/main.liy");
    let text = fs::read_to_string(&util).unwrap();
    fs::write(&util, text.clone() + "\n// changed dependency\n").unwrap();
    let stale = reject(102, "stale_revision");
    assert!(stale["error"]["details"]["paths"][0]
        .as_str()
        .unwrap()
        .ends_with("util/src/main.liy"));
    fs::write(&util, text).unwrap();
    fs::create_dir_all(root.join("src/demo")).unwrap();
    fs::write(
        root.join(ADDED),
        "module demo.extra;\nfn other() -> Int { 1 }\n",
    )
    .unwrap();
    reject(102, "plan_rejected");
    assert!(fs::read_to_string(root.join(ADDED))
        .unwrap()
        .contains("other"));
    fs::remove_file(root.join(ADDED)).unwrap();
    let grant = &approved["receipt"]["leases"][0];
    let id = grant["session_id"].as_str().unwrap();
    let mut daemon = Daemon::start(root);
    assert_eq!(
        daemon.rpc("session.lock.renew", by_handle(id, grant, 104))["ok"],
        true
    );
    reject(105, "lease_changed");
    let changed = approval(root);
    assert_ne!(approved["revision"], changed["revision"]);
    modern(root, &["close", id, "--now-ms", "106"], 0);
    assert_eq!(
        reject(107, "plan_rejected")["error"]["details"]["conflicts"][0]["cause"]["kind"],
        "closed_session"
    );
    assert!(!root.join(ADDED).exists());
}

fn checkpoint_copy(root: &Path, checkpoint: &Value) -> TempDir {
    let snapshot = tempdir().unwrap();
    let id = checkpoint["checkpoint"]["id"].as_str().unwrap();
    let sub = Path::new(".liyana-checkpoints").join(id);
    copy_tree(&root.join(&sub), &snapshot.path().join(&sub));
    cli(snapshot.path(), &["checkpoint", "restore", id], 0);
    snapshot
}

#[test]
fn two_publishers_and_a_checkpoint_observe_only_whole_revisions() {
    for round in 0..3 {
        let dir = combined_fixture();
        let root = &dir.path().join("app");
        let original = sha256(&root.join(ENTRY));
        let mut requests = vec![];
        let mut reviews = vec![];
        for id in ["111", "222"] {
            let mut plan = read_json(&root.join(PLAN));
            let doc = format!("{id}.json");
            write_json(&root.join(&doc), &body_edit("handle_result", id));
            plan["operations"][0]["patch"] = json!(doc);
            for entry in plan["operations"].as_array_mut().unwrap() {
                entry["operation_id"] =
                    json!(format!("{id}-{}", entry["operation_id"].as_str().unwrap()));
            }
            plan["operations"][0]["depends_on"] = json!([format!("{id}-op-valid-add")]);
            let plan_path = format!("plan-{id}.json");
            write_json(&root.join(&plan_path), &plan);
            let reviewed = modern(root, &["plan", &plan_path, "--now-ms", "60"], 0);
            let rec = format!("review-{id}.json");
            write_json(&root.join(&rec), &reviewed["receipt"]);
            reviews.push(reviewed);
            requests.push(args(&[
                "session",
                "apply",
                &plan_path,
                "--receipt",
                &rec,
                "--request-id",
                id,
                "--now-ms",
                "100",
            ]));
        }
        if round % 2 == 1 {
            requests.reverse();
            reviews.reverse();
        }
        requests.push(args(&["checkpoint", "create"]));
        let replies = race(root, &requests);
        let winner = replies[..2].iter().position(|v| v["ok"] == true).unwrap();
        let loser = &replies[1 - winner];
        assert_eq!(loser["ok"], false, "{loser}");
        assert_eq!(replies[winner]["revision"], reviews[winner]["revision"]);
        let output = &reviews[winner]["receipt"]["outputs"];
        for file in [ENTRY, ADDED] {
            assert_eq!(sha256(&root.join(file)), output[file]);
        }
        let copy = checkpoint_copy(root, &replies[2]);
        let snap = sha256(&copy.path().join(ENTRY));
        if snap == original {
            assert!(!copy.path().join(ADDED).exists());
        } else {
            assert_eq!(snap, output[ENTRY]);
            assert_eq!(sha256(&copy.path().join(ADDED)), output[ADDED]);
        }
        assert_eq!(
            read_json(&root.join(STATE))["completed"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn publication_renewal_close_and_restore_share_a_lock_order() {
    for _ in 0..2 {
        // The project is an isolated disposable copy. This race uses two
        // existing items so that a restore can replace the complete file set.
        let dir = fixture();
        let root = dir.path();
        create(root);
        let owner = create(root);
        let grant = acquire(root, &owner, "handle_result", 10, 5000);
        let checkpoint = cli(root, &["checkpoint", "create"], 0);
        let original = sha256(&root.join(ENTRY));
        let review = approval(root);
        let results = race(
            root,
            &[
                args(&[
                    "session",
                    "apply",
                    PLAN,
                    "--receipt",
                    RECEIPT,
                    "--request-id",
                    "r",
                    "--now-ms",
                    "101",
                ]),
                args(&[
                    "session",
                    "lock",
                    "renew",
                    &owner,
                    "--handle",
                    grant["handle"].as_str().unwrap(),
                    "--generation",
                    &grant["generation"].to_string(),
                    "--now-ms",
                    "101",
                ]),
                args(&["session", "close", &owner, "--now-ms", "101"]),
                args(&[
                    "checkpoint",
                    "restore",
                    checkpoint["checkpoint"]["id"].as_str().unwrap(),
                ]),
            ],
        );
        assert_eq!(results[2]["ok"], true);
        assert_eq!(
            results[3]["checkpoint"]["id"],
            checkpoint["checkpoint"]["id"]
        );
        let final_hash = sha256(&root.join(ENTRY));
        assert!(
            final_hash == original
                || (results[0]["ok"] == true && final_hash == review["receipt"]["outputs"][ENTRY])
        );
        if results[0]["ok"] == false {
            assert_eq!(final_hash, original);
            assert!(matches!(
                results[0]["error"]["kind"].as_str(),
                Some("lease_changed" | "plan_rejected")
            ));
        }
        assert_eq!(modern(root, &["list"], 0)["locks"], json!([]));
    }
}

#[test]
fn standalone_patch_versions_keep_their_documented_ownership_boundary() {
    let dir = fixture();
    let root = dir.path();
    let owner = create(root);
    acquire(root, &owner, "handle_result", 10, 5000);
    let state = fs::read(root.join(STATE)).unwrap();
    for value in ["111", "222"] {
        let name = format!("{value}.json");
        let mut doc = body_edit("handle_result", value);
        write_json(&root.join(&name), &doc);
        let preview = cli(root, &["patch", "--preview", &name, "--protocol", "1.1"], 0);
        doc["receipt"] = preview["receipt"].clone();
        write_json(&root.join(format!("guarded-{name}")), &doc);
    }
    for value in ["111", "222"] {
        let name = format!("{value}.json");
        assert_eq!(cli(root, &["patch", "--apply", &name], 0)["ok"], true);
        assert!(fs::read_to_string(root.join(ENTRY))
            .unwrap()
            .contains(value));
    }
    let path = "guarded-111.json";
    let stale = cli(root, &["patch", "--apply", path, "--protocol", "1.1"], 1);
    assert_eq!(stale["conflicts"][0]["reason"], "files_changed");
    assert!(fs::read_to_string(root.join(ENTRY))
        .unwrap()
        .contains("222"));
    let mut doc = read_json(&root.join("111.json"));
    doc["receipt"] = cli(
        root,
        &["patch", "--preview", "111.json", "--protocol", "1.1"],
        0,
    )["receipt"]
        .clone();
    write_json(&root.join(path), &doc);
    assert_eq!(
        cli(root, &["patch", "--apply", path, "--protocol", "1.1"], 0)["ok"],
        true
    );
    assert!(fs::read_to_string(root.join(ENTRY))
        .unwrap()
        .contains("111"));
    assert_eq!(fs::read(root.join(STATE)).unwrap(), state);
}

fn team() -> TempDir {
    let dir = tempdir().unwrap();
    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/e7/session_team");
    for sub in ["src", "tests", "patches"] {
        copy_tree(&input.join(sub), &dir.path().join(sub));
    }
    fs::copy(input.join(MANIFEST), dir.path().join(MANIFEST)).unwrap();
    fs::create_dir_all(dir.path().join("plans")).unwrap();
    dir
}

fn team_plan(root: &Path, signature: bool) -> Value {
    let a = create(root);
    let b = create(root);
    let c = create(root);
    acquire(root, &a, "price", 10, 5000);
    acquire(root, &b, "tax", 10, 5000);
    acquire(root, if signature { &a } else { &c }, "total", 10, 5000);
    acquire(root, &c, "cart_total", 10, 5000);
    let mut entries = vec![
        operation(
            &a,
            "price",
            if signature {
                "patches/signature.json"
            } else {
                "patches/price.json"
            },
        ),
        operation(&b, "tax", "patches/tax.json"),
    ];
    if !signature {
        let mut cart = operation(&c, "cart", "patches/cart.json");
        cart["depends_on"] = json!(["price", "tax"]);
        entries.insert(0, cart);
    }
    let plan = json!({"protocol_version":"1.2","operations":entries});
    write_json(&root.join(PLAN), &plan);
    plan
}

fn finding<'a>(report: &'a Value, selector: &str) -> &'a Value {
    report["impact"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["selector"] == selector)
        .unwrap_or_else(|| panic!("no {selector} in {}", report["impact"]))
}

#[test]
fn impact_compares_resolved_programs_without_running_tests() {
    let dir = team();
    let root = dir.path();
    team_plan(root, true);
    let original = fs::read(root.join("src/math.liy")).unwrap();
    let state = fs::read(root.join(STATE)).unwrap();
    let inspect = |code| modern(root, &["plan", PLAN, "--impact", "--now-ms", "100"], code);
    let report = inspect(0);
    assert_eq!(
        report,
        Daemon::start(root).rpc(
            "session.plan",
            json!({"plan":PLAN,"now_ms":100,"impact":true})
        )
    );
    assert_eq!(report["impact"]["revision"], report["revision"]);
    assert_eq!(report["impact"]["complete"], true, "{}", report["impact"]);
    for (id, selector) in [("price", "shop.math.price"), ("tax", "shop.math.tax")] {
        let change = finding(&report, selector);
        assert_eq!(change["key"]["operation_id"], id);
        assert_eq!(change["file"], "src/math.liy");
        assert_eq!(change["implementation_only"], id == "tax");
        assert_eq!(change["signature_changed"], id == "price");
        assert_eq!(change["contract_changed"], id == "price");
        assert_eq!(change["public_interface"], id == "price");
        assert!(change["callers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["selector"] == "shop.main.total"
                && l["evidence"] == "direct"
                && l["file"] == ENTRY));
        assert!(change["tests"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["selector"] == "shop.cart_test.cart_total"
                && l["evidence"] == "inferred"
                && l["reason"] == "transitive_caller"
                && l["file"] == "tests/cart_test.liy"));
    }
    let truncated = modern(
        root,
        &["plan", PLAN, "--impact", "--limit", "1", "--now-ms", "100"],
        0,
    );
    assert_eq!(truncated["impact"]["truncated"], true);
    assert_eq!(truncated["impact"]["complete"], false);
    assert_eq!(truncated["revision"], report["revision"]);
    let file = root.join("tests/cart_test.liy");
    let test = fs::read_to_string(&file).unwrap();
    // It is intentionally false at runtime. Impact analysis may only compile it.
    fs::write(&file, test.replace("total(2), 6", "total(2), 1000")).unwrap();
    let changed = inspect(0);
    assert_ne!(changed["revision"], report["revision"]);
    fs::remove_file(&file).unwrap();
    let uncovered = inspect(0);
    assert_eq!(
        finding(&uncovered, "shop.math.tax")["test_coverage"],
        "unknown"
    );
    assert_eq!(uncovered["impact"]["complete"], false);
    fs::write(&file, "fn unfinished(").unwrap();
    let unknown = inspect(1);
    assert_eq!(unknown["impact"]["complete"], false);
    assert!(unknown["impact"]["unknowns"]
        .as_array()
        .unwrap()
        .iter()
        .any(|u| u["kind"] == "skipped_file"));
    fs::write(&file, &test).unwrap();
    assert_eq!(fs::read(root.join(STATE)).unwrap(), state);
    assert_eq!(fs::read(root.join("src/math.liy")).unwrap(), original);
    assert!(!root.join("target").exists());
}

#[test]
fn impact_exposes_attempted_signature_and_effect_changes_after_failed_validation() {
    let dir = team();
    let root = dir.path();
    team_plan(root, true);
    let path = root.join("patches/signature.json");
    let mut doc = read_json(&path);
    // Keep the caller unchanged so it lacks an argument and the new effect.
    doc["operations"].as_array_mut().unwrap().pop();
    doc["operations"][0]["effects"] = json!(["io"]);
    write_json(&path, &doc);
    let result = modern(root, &["plan", PLAN, "--impact", "--now-ms", "100"], 1);
    assert_eq!(result["impact"]["complete"], false);
    assert!(result.get("receipt").is_none());
    let attempted = finding(&result, "shop.math.price");
    assert_eq!(attempted["effects_changed"], true, "{attempted}");
    assert_eq!(attempted["signature_changed"], true);
    assert_eq!(attempted["contract_changed"], true);
    assert_eq!(attempted["public_interface"], true);
    assert!(!attempted["callers"].as_array().unwrap().is_empty());
}

#[test]
fn groups_never_assign_stale_or_unresolved_work() {
    let dir = team();
    let root = dir.path();
    let plan = team_plan(root, false);
    let state = fs::read(root.join(STATE)).unwrap();
    let before = sha256(&root.join("src/math.liy"));
    let groups = modern(root, &["plan", PLAN, "--groups", "--now-ms", "200"], 0);
    let mut daemon = Daemon::start(root);
    let params = json!({"plan":PLAN,"groups":true,"now_ms":200});
    assert_eq!(groups, daemon.rpc("session.plan", params.clone()));
    let text = Command::new(support::liyana())
        .current_dir(root)
        .args(["session", "plan", PLAN, "--groups", "--now-ms", "150"])
        .output()
        .unwrap();
    assert!(text.status.success(), "{text:?}");
    let text = String::from_utf8(text.stdout).unwrap();
    let ready = text
        .lines()
        .find(|line| line.starts_with("ready "))
        .unwrap();
    assert!(ready.contains("price") && ready.contains("tax"));
    assert!(text
        .lines()
        .any(|line| line.starts_with("later ") && line.contains("cart")));
    let suggestions = &groups["suggestions"];
    assert_eq!(suggestions["revision"], groups["revision"]);
    let stages = suggestions["groups"].as_array().unwrap();
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0]["status"], "ready");
    assert_eq!(stages[1]["status"], "later");
    assert_eq!(stages[0]["tasks"][0]["key"]["operation_id"], "price");
    assert_eq!(stages[0]["tasks"][1]["key"]["operation_id"], "tax");
    assert_eq!(stages[1]["tasks"][0]["key"]["operation_id"], "cart");
    assert_eq!(
        stages[1]["tasks"][0]["depends_on"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(suggestions["coordination"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["kind"] == "shared_caller" && r["selectors"][0] == "shop.main.total"));
    let limited = modern(
        root,
        &["plan", PLAN, "--groups", "--now-ms", "200", "--limit", "1"],
        0,
    );
    assert_eq!(limited["suggestions"]["groups"], json!([]));
    assert!(!limited["suggestions"]["unknowns"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(fs::read(root.join(STATE)).unwrap(), state);
    assert_eq!(sha256(&root.join("src/math.liy")), before);
    let mut old = params.clone();
    old["if_revision"] = groups["revision"].clone();
    let source = fs::read_to_string(root.join(ENTRY)).unwrap();
    fs::write(root.join(ENTRY), source.clone() + "\n// moved on\n").unwrap();
    let stale = daemon.rpc("session.plan", old.clone());
    assert_eq!(
        stale["suggestions"]["blockers"][0]["kind"],
        "stale_revision"
    );
    assert_eq!(stale["suggestions"]["groups"], json!([]));
    assert!(stale.get("receipt").is_none());
    fs::write(root.join(ENTRY), source).unwrap();
    let grant = &groups["receipt"]["leases"][0];
    assert_eq!(
        daemon.rpc(
            "session.lock.renew",
            by_handle(grant["session_id"].as_str().unwrap(), grant, 150)
        )["ok"],
        true
    );
    assert_eq!(
        daemon.rpc("session.plan", old)["suggestions"]["groups"],
        json!([])
    );
    let mut cycle = plan.clone();
    cycle["operations"][1]["depends_on"] = json!(["cart"]);
    write_json(&root.join(PLAN), &cycle);
    let cyclic = modern(root, &["plan", PLAN, "--groups", "--now-ms", "200"], 1);
    assert_eq!(
        cyclic["suggestions"]["blockers"][0]["kind"],
        "dependency_cycle"
    );
    assert_eq!(cyclic["suggestions"]["groups"], json!([]));
    let mut wrong = plan.clone();
    wrong["operations"][1]["session_id"] = plan["operations"][2]["session_id"].clone();
    write_json(&root.join(PLAN), &wrong);
    let occupied = daemon.rpc("session.plan", params.clone());
    assert_eq!(occupied["suggestions"]["groups"], json!([]));
    let blocked = &occupied["suggestions"]["blockers"][0];
    assert_eq!(blocked["kind"], "foreign_owner");
    assert_eq!(
        blocked["details"]["owner"],
        plan["operations"][1]["session_id"]
    );
    write_json(&root.join(PLAN), &plan);
    let repaired = daemon.rpc("session.plan", params);
    schema(&repaired);
    assert!(repaired["receipt"].is_object());
    assert_eq!(repaired["suggestions"]["groups"], suggestions["groups"]);
    assert_ne!(repaired["revision"], groups["revision"]);
    assert_eq!(sha256(&root.join("src/math.liy")), before);
}

#[test]
fn suggestions_explain_signature_callers_and_overlapping_blocks_and_additions() {
    let dir = team();
    let root = dir.path();
    let plan = team_plan(root, true);
    let review = modern(root, &["plan", PLAN, "--groups", "--now-ms", "100"], 0);
    assert!(review["suggestions"]["coordination"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["kind"] == "signature_caller"
            && r["selectors"] == json!(["shop.math.price", "shop.main.total"])));
    let old = fs::read(root.join(STATE)).unwrap();
    let patch = |index: usize, op: Value| {
        let path = plan["operations"][index]["patch"].as_str().unwrap();
        write_json(&root.join(path), &json!({"operations":[op]}));
    };
    let expect = |kind: &str| {
        let result = modern(root, &["plan", PLAN, "--groups", "--now-ms", "100"], 1);
        let suggested = &result["suggestions"];
        assert_eq!(suggested["groups"], json!([]));
        assert!(
            suggested["blockers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["kind"] == kind && r["operations"].as_array().unwrap().len() == 2),
            "{suggested}"
        );
        assert_eq!(fs::read(root.join(STATE)).unwrap(), old);
    };
    for i in 0..2 {
        patch(
            i,
            json!({"kind":"add_item","target_file":"src/math.liy","source":"const RATE: Int = 3;"}),
        );
    }
    expect("duplicate_declaration");
    let code =
        "module shop.point;\nstruct P { x: Int }\nimpl P {\n    fn a(self) -> Int { 1 }\n}\n";
    fs::write(root.join("src/point.liy"), code).unwrap();
    patch(0, json!({"kind":"remove_item","symbol":"impl P"}));
    patch(
        1,
        json!({"kind":"replace_signature","target_function":"P::a","requires":"self.x >= 0"}),
    );
    expect("enclosing_member");
}

#[test]
fn history_is_ordered_private_incremental_and_reports_retention_gaps() {
    let dir = fixture();
    let root = dir.path();
    let a = modern(
        root,
        &["create", "--label", "private label", "--now-ms", "1"],
        0,
    )["session"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let b = create(root);
    let mut daemon = Daemon::start(root);
    let leaked = format!("{}/private-operation", root.display());
    let grant = modern(
        root,
        &[
            "lock",
            "acquire",
            &a,
            "--for",
            "main",
            "--operation-id",
            &leaked,
            "--now-ms",
            "2",
            "--lease-ms",
            "5",
        ],
        0,
    );
    let mut params = by_handle(&a, &grant["lock"], 3);
    params["lease_ms"] = json!(4);
    assert_eq!(daemon.rpc("session.lock.renew", params)["ok"], true);
    let reclaimed = acquire(root, &b, "main", 7, 5);
    assert_eq!(
        daemon.rpc("session.lock.release", by_handle(&b, &reclaimed, 8))["ok"],
        true
    );
    let before = fs::read(root.join(STATE)).unwrap();
    let first = modern(root, &["activity", "--limit", "3"], 0);
    assert_eq!(first, daemon.rpc("session.activity", json!({"limit":3})));
    assert_eq!(first["next_cursor"], 3);
    assert_eq!(first["has_more"], true);
    assert_eq!(first["gap"], false);
    assert_eq!(fs::read(root.join(STATE)).unwrap(), before);
    drop(daemon);
    let mut daemon = Daemon::start(root);
    let second = daemon.rpc("session.activity", json!({"after":first["next_cursor"]}));
    assert_eq!(second, modern(root, &["activity", "--after", "3"], 0));
    assert_eq!(second["next_cursor"], 6);
    let events = first["events"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["events"].as_array().unwrap());
    for (i, (event, kind)) in events
        .zip(["create", "create", "acquire", "renew", "reclaim", "release"])
        .enumerate()
    {
        assert_eq!(event["sequence"], i + 1);
        assert_eq!(event["kind"], kind);
        assert!(event["revision"].is_string());
        let data = event.to_string();
        assert!(
            !data.contains("private") && !data.contains(root.to_str().unwrap()),
            "{data}"
        );
    }
    assert_eq!(second["events"][1]["sessions"], json!([b, a]));
    let requests = [
        args(&["session", "lock", "acquire-many", &a, "--for", "main"]),
        args(&[
            "session",
            "lock",
            "acquire-many",
            &b,
            "--for",
            "helper_status",
        ]),
    ];
    race(root, &requests);
    modern(root, &["close", &a], 0);
    let updates = daemon.rpc("session.activity", json!({"after":6}));
    assert_eq!(updates["latest"], 10);
    assert_eq!(updates["events"][3]["kind"], "close");
    assert_eq!(updates["events"][2]["kind"], "release");
    let retain = updates["retention"].as_u64().unwrap();
    for _ in 0..retain + 2 {
        daemon.rpc("session.create", json!({}));
    }
    let missed = modern(root, &["activity", "--after", "10", "--limit", "1000"], 0);
    assert_eq!(missed["gap"], true);
    assert_eq!(missed["earliest"], 13);
    assert_eq!(missed["events"].as_array().unwrap().len(), retain as usize);
    assert_eq!(missed["has_more"], false);
    assert_eq!(missed["next_cursor"], missed["latest"]);
    let resume =
        Daemon::start(root).rpc("session.activity", json!({"after":missed["next_cursor"]}));
    assert_eq!(resume["events"], json!([]));
    assert_eq!(resume["gap"], false);
    assert_eq!(
        modern(root, &["activity", "--after", "999999"], 1)["error"]["kind"],
        "invalid_cursor"
    );
}

#[test]
fn handover_reconciles_lease_loss_reassignment_closure_and_lost_responses() {
    let dir = combined_fixture();
    let root = &dir.path().join("app");
    let mut daemon = Daemon::start(root);
    let proposed = modern(root, &["handover", PLAN, "--now-ms", "60"], 0);
    assert_eq!(proposed["tasks"][0]["status"], "proposed");
    assert_eq!(proposed["remaining"].as_array().unwrap().len(), 3);
    let initial = approval(root);
    let before = fs::read(root.join(STATE)).unwrap();
    let read = |now: &str| {
        modern(
            root,
            &[
                "handover",
                PLAN,
                "--receipt",
                RECEIPT,
                "--request-id",
                "transfer",
                "--now-ms",
                now,
            ],
            0,
        )
    };
    let ready = read("120");
    assert_eq!(
        ready,
        daemon.rpc(
            "session.handover",
            json!({"plan":PLAN,"receipt":initial["receipt"],"request_id":"transfer","now_ms":120})
        )
    );
    assert_eq!(ready["review_status"], "validated");
    assert_eq!(ready["tasks"][1]["status"], "validated");
    assert_eq!(
        ready["tasks"][1]["depends_on"][0]["operation_id"],
        "op-valid-add"
    );
    assert_eq!(ready["locks"][0]["expires_ms"], 1010);
    assert_eq!(ready["current_revision"], initial["revision"]);
    assert_eq!(fs::read(root.join(STATE)).unwrap(), before);
    let former = ready["locks"][0]["session_id"].as_str().unwrap();
    modern(root, &["close", former, "--now-ms", "121"], 0);
    let stale = read("122");
    assert_eq!(stale["review_status"], "stale");
    assert_eq!(stale["locks"], json!([]));
    assert_eq!(stale["tasks"][1]["status"], "abandoned");
    assert_eq!(stale["closed_sessions"], json!([former]));
    let replacement = create(root);
    acquire(root, &replacement, "handle_result", 123, 200);
    assert_eq!(
        apply_plan(root, "transfer", 124, 1)["error"]["kind"],
        "plan_rejected"
    );
    let mut plan = read_json(&root.join(PLAN));
    plan["operations"][0]["session_id"] = json!(replacement);
    write_json(&root.join(PLAN), &plan);
    assert_eq!(read("125")["review_status"], "stale");
    let renewed = review(root, 126, 0);
    write_json(&root.join(RECEIPT), &renewed["receipt"]);
    let before = read("127");
    assert_eq!(before["review_status"], "validated");
    let params = json!({"request_id":"transfer","receipt":RECEIPT,"plan":PLAN,"now_ms":128});
    let done = daemon.rpc("session.apply", params);
    assert_eq!(done["ok"], true, "{done}");
    drop(daemon);
    let once = fs::read(root.join(STATE)).unwrap();
    assert_eq!(apply_plan(root, "transfer", 5000, 0), done);
    let resumed = read("5000");
    assert_eq!(resumed["review_status"], "published");
    assert_eq!(resumed["request_status"], "published");
    assert_eq!(resumed["remaining"], json!([]));
    assert_eq!(resumed["locks"], json!([]));
    assert_eq!(resumed["completed"][0]["outputs_match"], true);
    assert_eq!(resumed["tasks"][1]["status"], "applied");
    let delta = Daemon::start(root).rpc("session.activity", json!({"after":before["latest"]}));
    assert_eq!(delta["events"].as_array().unwrap().len(), 1);
    let event = &delta["events"][0];
    assert_eq!(event["kind"], "apply");
    assert_eq!(event["revision"], renewed["revision"]);
    assert_eq!(event["request_ref"], resumed["completed"][0]["request_ref"]);
    assert_eq!(
        event["operation_refs"][1],
        resumed["tasks"][1]["operation_ref"]
    );
    assert!(event["selectors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s.as_str().unwrap().contains("handle_result")));
    assert!(!event.to_string().contains("transfer"));
    assert_eq!(fs::read(root.join(STATE)).unwrap(), once);
    fs::remove_file(root.join(PLAN)).unwrap();
    fs::write(root.join(ENTRY), "// later checkout").unwrap();
    let changed = modern(root, &["handover", "--request-id", "transfer"], 0);
    assert_eq!(changed["completed"][0]["outputs_match"], false);
    assert_eq!(changed["request_status"], "published");
}

fn plan_schema() -> jsonschema::JSONSchema {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("docs/agent-tooling/schemas/session-plan-1.2.schema.json");
    jsonschema::JSONSchema::compile(&read_json(&path)).unwrap()
}

#[test]
fn plan_examples_follow_the_wire_schema_and_graph_validation_is_separate() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/e7/session_protocol/plans");
    let validator = plan_schema();
    // A cycle is representable on the wire. Resolution reports the actual cycle.
    for file in ["dependencies.json", "cycle.json"] {
        let plan = read_json(&folder.join(file));
        assert!(validator.is_valid(&plan), "{file}");
        for (field, value) in [
            ("session_id", json!(" ")),
            ("operation_id", Value::Null),
            ("patch", json!("")),
            ("depends_on", json!([{"operation_id":"helper"}])),
            ("depends", json!(["helper"])),
        ] {
            let mut invalid = plan.clone();
            invalid["operations"][0][field] = value;
            assert!(!validator.is_valid(&invalid), "{invalid}");
        }
    }
}

#[test]
fn published_team_walkthrough_survives_a_lost_rpc_response() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/e7/session_team/workflow.py");
    let isolated = tempdir().unwrap();
    let output = Command::new("python3")
        .env("LIYANA", support::liyana())
        .current_dir(isolated.path())
        .arg(path)
        .args(["--publish", "--evidence"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(plan_schema().is_valid(&report["plan"]));
    for name in ["review", "before", "after", "activity", "replay"] {
        schema(&report[name]);
    }
    assert_eq!(report["prepare"], json!([["price", "tax"], ["cart"]]));
    assert_eq!(
        report["review"]["revision"],
        report["activity"]["events"][0]["revision"]
    );
    assert_eq!(report["before"]["review_status"], "validated");
    assert_eq!(report["after"]["request_status"], "published");
    assert_eq!(report["after"]["remaining"], json!([]));
    assert_eq!(report["replay"]["applied_ms"], 65);
    assert_eq!(report["passed"], 1);
    assert_eq!(report["restored"], true);
    assert!(fs::read_dir(isolated.path()).unwrap().next().is_none());
}

#[test]
fn migrated_project_retains_leases_but_needs_a_new_review() {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/e7/session_team/migration.py");
    let isolated = tempdir().unwrap();
    let compiler = support::liyana();
    let result = Command::new("python3")
        .current_dir(isolated.path())
        .arg(script)
        .args([compiler, compiler])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["migrated"], true);
    assert_eq!(report["stale"], "operations_changed");
    assert_eq!(
        report["published"],
        json!(["src/main.liy", "src/math.liy", "tests/cart_test.liy"])
    );
    assert_eq!(report["passed"], 1);
    assert!(fs::read_dir(isolated.path()).unwrap().next().is_none());
}
