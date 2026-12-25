//! What the test files share. Use it with `mod support;`.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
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

fn copy_compiler(from: &Path, to: &Path) {
    for _ in 0..50 {
        match std::fs::copy(from, to) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // Another `cargo` command replaces the file now.
                std::thread::sleep(Duration::from_millis(100));
            }
            copied => {
                copied.expect("copy aic");
                return;
            }
        }
    }
    panic!("{} is gone", from.display());
}

extern "C" fn remove_copy() {
    let _ = std::fs::remove_dir_all(folder_of_copy());
}
