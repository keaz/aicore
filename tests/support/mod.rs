//! What the test files share. Use it with `mod support;`.

// Most test files need only a part of it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

pub mod corpus;
pub mod library;
#[cfg(unix)]
mod recording;

static COPY: OnceLock<String> = OnceLock::new();

extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

/// The path of the compiler that the tests start.
///
/// It is a copy for this process. On macOS each `cargo` command deletes
/// `target/debug/liyana` and puts it there again, also when nothing changed. So with
/// `make -j` a test that starts that file sometimes does not find it.
///
/// When the tests record what they compile (`LIYANA_RECORD_CORPUS`), it is a program that
/// writes the sources of the command down and then becomes the copy.
pub fn liyana() -> &'static str {
    let copy = copy_of_process();
    #[cfg(unix)]
    if let Some(caller) = corpus::caller(FILE) {
        return recording::recorder(caller, copy);
    }
    copy
}

/// Like [`liyana`], but always the compiler itself, for a test that puts it into an archive
/// together with its [`old_name`]. Nobody writes down what the program of the archive compiles.
pub fn compiler_for_archive() -> &'static str {
    old_name();
    copy_of_process()
}

/// The old name of the command, next to the compiler that it starts. Nobody writes down what
/// it compiles, so its tests use sources of the repository.
pub fn old_name() -> &'static str {
    static OLD_NAME: OnceLock<String> = OnceLock::new();
    OLD_NAME.get_or_init(|| {
        let copy = Path::new(copy_of_process()).with_file_name("aic");
        copy_compiler(Path::new(env!("CARGO_BIN_EXE_aic")), &copy);
        copy.into_os_string().into_string().expect("a UTF-8 path")
    })
}

/// The file of these tests.
const FILE: &str = concat!("tests/", env!("CARGO_CRATE_NAME"), ".rs");

fn copy_of_process() -> &'static str {
    COPY.get_or_init(|| {
        let folder = folder_of_copy();
        std::fs::create_dir_all(&folder).expect("make the folder for the copy of liyana");
        // SAFETY: `remove_copy` takes nothing and does not panic.
        unsafe { atexit(remove_copy) };
        let copy = folder.join("liyana");
        copy_compiler(Path::new(env!("CARGO_BIN_EXE_liyana")), &copy);
        copy.into_os_string().into_string().expect("a UTF-8 path")
    })
}

fn folder_of_copy() -> PathBuf {
    let name = format!("compiler-{}", std::process::id());
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(name)
}

/// Copies the compiler, also while another `cargo` command replaces it.
///
/// On Unix `cp` does it. When this process wrote the file, a process that another test
/// starts at the same moment would hold it open for writing until its `exec`, and Linux
/// does not start such a file ("Text file busy").
pub fn copy_compiler(from: &Path, to: &Path) {
    #[cfg(unix)]
    if recording::copy_recorder(from, to) {
        return;
    }
    copy_file_that_changes(from, to);
}

fn copy_file_that_changes(from: &Path, to: &Path) {
    for _ in 0..50 {
        if from.exists() && copy_file(from, to) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("cannot copy {} to {}", from.display(), to.display());
}

#[cfg(unix)]
fn copy_file(from: &Path, to: &Path) -> bool {
    let status = Command::new("cp").arg(from).arg(to).status();
    status.expect("run cp").success()
}

#[cfg(not(unix))]
fn copy_file(from: &Path, to: &Path) -> bool {
    std::fs::copy(from, to).is_ok()
}

extern "C" fn remove_copy() {
    #[cfg(unix)]
    recording::remove();
    let _ = std::fs::remove_dir_all(folder_of_copy());
}
