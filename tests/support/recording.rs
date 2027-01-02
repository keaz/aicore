//! `support::liyana()` while the tests record: each test has its own path to the program of
//! `tests/port/recorder.rs`. The file next to it names the test and the compiler.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use super::corpus::{self, Caller, Fields};

const SOURCES: [&str; 2] = [
    include_str!("../port/recorder.rs"),
    include_str!("corpus.rs"),
];

/// The file that belongs to a link.
fn caller_file(link: &Path) -> PathBuf {
    PathBuf::from(format!("{}.caller", link.display()))
}

/// The folder for the links of this process.
fn links(records: &Path) -> PathBuf {
    records.join(format!("links-{}", std::process::id()))
}

pub fn remove() {
    if let Some(records) = corpus::folder() {
        let _ = std::fs::remove_dir_all(links(records));
    }
}

/// The path of the program that records for the test of `caller` and starts `compiler`.
pub fn recorder(caller: Caller, compiler: &str) -> &'static str {
    static LINKS: Mutex<BTreeMap<String, &'static str>> = Mutex::new(BTreeMap::new());
    let mut known = LINKS.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(link) = known.get(&caller.test) {
        return link;
    }
    let folder = links(&caller.folder).join(known.len().to_string());
    std::fs::create_dir_all(&folder).expect("make the folder for a link");
    let link = folder.join("liyana");
    let mut fields = caller.fields();
    fields.push(("compiler".to_string(), compiler.as_bytes().to_vec()));
    write_link(program(&caller.folder), &link, &fields);
    let link = link.into_os_string().into_string().expect("a UTF-8 path");
    let link: &'static str = Box::leak(link.into_boxed_str());
    known.insert(caller.test, link);
    link
}

fn write_link(program: &Path, link: &Path, fields: &Fields) {
    corpus::write_whole(&caller_file(link), &corpus::encode(fields)).expect("write the caller");
    // On macOS a hard link can be identified by the cached recorder's name in the
    // test's folder. No such path exists, and launch can fail before main. Give
    // each path its own executable, just as for a copy to another disk.
    if cfg!(target_os = "macos") || std::fs::hard_link(program, link).is_err() {
        super::copy_file_that_changes(program, link);
    }
}

/// Copies the compiler behind the recorder `from` too. False: `from` is no recorder.
pub fn copy_recorder(from: &Path, to: &Path) -> bool {
    let Ok(bytes) = std::fs::read(caller_file(from)) else {
        return false;
    };
    // In the same folder, because the compiler looks for `std` next to itself.
    let copy = to.with_file_name("liyana-that-is-recorded");
    let mut fields = corpus::decode(&bytes);
    for (name, value) in &mut fields {
        if name == "compiler" {
            let compiler = String::from_utf8(value.clone()).expect("a UTF-8 path");
            super::copy_file_that_changes(Path::new(&compiler), &copy);
            *value = copy.to_str().expect("a UTF-8 path").as_bytes().to_vec();
        }
    }
    write_link(from, to, &fields);
    true
}

/// The program of `tests/port/recorder.rs`. The first process that needs it builds it.
fn program(records: &Path) -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        SOURCES.hash(&mut hash);
        let program = records.join(format!("recorder-{:016x}", hash.finish()));
        if !program.exists() {
            let part = records.join(format!("recorder-{}", std::process::id()));
            let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/port/recorder.rs");
            let status = Command::new("rustc")
                .args(["--edition=2021", "-O", "--crate-name=recorder", "-o"])
                .arg(&part)
                .arg(source)
                .status();
            assert!(status.expect("run rustc").success(), "build the recorder");
            std::fs::rename(&part, &program).expect("rename the recorder");
        }
        program
    })
}
