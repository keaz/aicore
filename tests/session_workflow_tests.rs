//! Run real clients in disposable copies. Neither CLI nor daemon may rely on
//! process-local state, a particular spelling of the root, or fixed session IDs.
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const ENTRY: &str = "src/main.aic";
const MANIFEST: &str = "aic.toml";
const PLAN: &str = "plans/valid_plan.json";
const STATE: &str = ".aic-sessions/state.json";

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
    let out = Command::new(support::aic())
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
        "{args:?} {stderr} {stdout}"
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
        let mut child = Command::new(support::aic())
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
        assert!(!root.join("src/.aic-sessions").exists());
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
    fs::copy(root.join(ENTRY), loose.join("file.aic")).unwrap();
    create(&loose);
    assert_eq!(
        daemon.rpc("session.list", json!({"project":"loose/file.aic"}))["sessions"]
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
    let error = Command::new(support::aic())
        .current_dir(root)
        .args(["session", "create", "--project", "."])
        .output()
        .unwrap();
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("back up"));
    let reply = Daemon::start(root).request("session.list", json!({"project":"src"}));
    assert!(reply.to_string().contains("divergent"));
    assert_eq!(fs::read(old).unwrap(), b"old registry");
    assert_eq!(fs::read(root.join(STATE)).unwrap(), before);
}
