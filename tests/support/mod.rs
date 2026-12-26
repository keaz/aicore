//! What the test files share. Use it with `mod support;`.

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

static COPY: OnceLock<String> = OnceLock::new();

extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

/// The path of the compiler that the tests start.
///
/// It is a copy for this process. On macOS each `cargo` command deletes
/// `target/debug/aic` and puts it there again, also when nothing changed. So with
/// `make -j` a test that starts that file sometimes does not find it.
pub fn aic() -> &'static str {
    COPY.get_or_init(|| {
        let folder = folder_of_copy();
        std::fs::create_dir_all(&folder).expect("make the folder for the copy of aic");
        // SAFETY: `remove_copy` takes nothing and does not panic.
        unsafe { atexit(remove_copy) };
        let copy = folder.join("aic");
        copy_compiler(Path::new(env!("CARGO_BIN_EXE_aic")), &copy);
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
    let _ = std::fs::remove_dir_all(folder_of_copy());
}
