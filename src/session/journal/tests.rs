use super::*;
use crate::session::tests::{write_plan, write_session_fixture};
use std::cell::RefCell;
use tempfile::{tempdir, TempDir};

const MAIN: &str = "src/main.aic";
const ADDED: &str = "src/helper/new.aic";
const EXIT: i32 = 77;

thread_local! {
    static FAULT:RefCell<Vec<(&'static str,usize)>>=const {RefCell::new(Vec::new())};
}

pub(super) fn inject(step: &str, index: usize) -> std::io::Result<()> {
    if std::env::var("SESSION_TEST_INTERRUPT").ok().as_deref() == Some(&format!("{step}/{index}")) {
        // Only in the unit test executable. Do not run destructors or cleanup.
        std::process::exit(EXIT);
    }
    FAULT.with(|queue| {
        let mut queue = queue.borrow_mut();
        if queue.last() == Some(&(step, index)) {
            queue.pop();
            return Err(std::io::Error::other(format!(
                "injected {step} failure at {index}"
            )));
        }
        Ok(())
    })
}

fn project() -> TempDir {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_session_fixture(root);
    let path = write_plan(
        root,
        &[json!([
            {"kind":"add_item","target_file":MAIN,"source":"const VALUE: Int = 42;"},
            {"kind":"create_file","target_file":ADDED,"content":"module helper.new;\nfn added() -> Int { 33 }\n"}
        ])],
    );
    let review =
        preview::command(root, &path, false, Some(20), preview::Options::default()).unwrap();
    assert!(review.ok, "{}", review.json);
    fs::write(
        root.join("receipt.json"),
        serde_json::to_vec(&review.json["receipt"]).unwrap(),
    )
    .unwrap();
    dir
}

fn submit(root: &Path) -> anyhow::Result<SessionReply> {
    publish::apply(
        root,
        &root.join("plan.json"),
        "change",
        Some(ReceiptSource::File(root.join("receipt.json"))),
        false,
        Some(22),
    )
}

#[test]
fn stage_commit_and_registry_failures_leave_the_original_revision() {
    for step in [("stage", 1), ("commit", 1), ("registry", 0)] {
        let dir = project();
        let root = dir.path();
        let main = fs::read(root.join(MAIN)).unwrap();
        let state = fs::read(state_path(root)).unwrap();
        FAULT.with(|q| q.borrow_mut().push(step));
        let err = submit(root).unwrap_err();
        assert!(
            err.to_string().contains(&format!("injected {}", step.0)),
            "{err:#}"
        );
        assert!(!pending(root).unwrap());
        assert_eq!(fs::read(state_path(root)).unwrap(), state);
        assert_eq!(fs::read(root.join(MAIN)).unwrap(), main);
        assert!(!root.join(ADDED).exists());
        assert!(!root.join("src/helper").exists());
        assert!(fs::read_dir(sessions_root(root)).unwrap().all(|p| !p
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".apply-")));
        assert!(submit(root).unwrap().ok);
    }
}

#[test]
fn failed_rollback_preserves_evidence_and_blocks_cooperating_clients_until_repaired() {
    let dir = project();
    let root = dir.path();
    let main = fs::read(root.join(MAIN)).unwrap();
    FAULT.with(|q| q.borrow_mut().extend([("rollback", 1), ("registry", 0)]));
    let err = submit(root).unwrap_err();
    assert_eq!(
        err.downcast_ref::<Problem>().unwrap().kind,
        "recovery_required"
    );
    assert!(pending(root).unwrap());
    let backup = sessions_root(root).join(PENDING).join("old-1");
    assert_eq!(fs::read(&backup).unwrap(), main);
    assert!(crate::checkpoint::create_checkpoint(root).is_err());
    assert!(crate::checkpoint::restore_checkpoint(root, "ckpt-0001")
        .unwrap_err()
        .to_string()
        .contains("session recover"));
    assert!(create_session(root, None, None).is_err());
    assert!(list_sessions(root, None).is_err());
    let edited = root.join(MAIN);
    fs::write(&edited, b"external version").unwrap();
    assert!(publish::recover(root).is_err());
    assert_eq!(fs::read(&edited).unwrap(), b"external version");
    assert_eq!(fs::read(&backup).unwrap(), main);
    fs::write(&edited, &main).unwrap();
    assert_eq!(
        publish::recover(root).unwrap().json["outcome"],
        "rolled_back"
    );
    assert!(!root.join(ADDED).exists());
    assert!(submit(root).unwrap().ok);
    assert_eq!(publish::recover(root).unwrap().json["outcome"], "clean");
}

#[test]
fn interruption_worker() {
    if let Some(root) = std::env::var_os("SESSION_TEST_PROJECT") {
        let result = submit(Path::new(&root));
        panic!("process failed to interrupt: {result:?}");
    }
}

#[test]
fn process_interruption_on_either_side_of_the_registry_commit_recovers_once() {
    for (step, committed) in [
        ("installed/0", false),
        ("installed/1", false),
        ("committed/0", true),
    ] {
        let dir = project();
        let root = dir.path();
        let main = fs::read(root.join(MAIN)).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "session::journal::tests::interruption_worker",
                "--nocapture",
            ])
            .env("SESSION_TEST_PROJECT", root)
            .env("SESSION_TEST_INTERRUPT", step)
            .output()
            .unwrap();
        assert_eq!(
            result.status.code(),
            Some(EXIT),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(pending(root).unwrap());
        assert!(crate::checkpoint::create_checkpoint(root).is_err());
        assert_eq!(
            publish::recover(root).unwrap().json["outcome"],
            if committed {
                "committed"
            } else {
                "rolled_back"
            }
        );
        assert_eq!(main != fs::read(root.join(MAIN)).unwrap(), committed);
        assert_eq!(root.join(ADDED).exists(), committed);
        let publications = || {
            let log = activity::activity(root, 0, 128).unwrap();
            log.json["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "apply")
                .count()
        };
        assert_eq!(publications(), usize::from(committed));
        let response = submit(root).unwrap();
        assert!(response.ok);
        assert!(!pending(root).unwrap());
        let state = fs::read(state_path(root)).unwrap();
        assert_eq!(submit(root).unwrap().json, response.json);
        assert_eq!(fs::read(state_path(root)).unwrap(), state);
        assert_eq!(load_state(root).unwrap().completed.len(), 1);
        assert_eq!(publications(), 1);
        assert_eq!(
            fs::read_to_string(root.join(MAIN))
                .unwrap()
                .matches("const VALUE")
                .count(),
            1
        );
    }
}
