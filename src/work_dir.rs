//! Folders for the temporary files of a command.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

/// A folder for temporary files. It goes away together with this value, and
/// also when a signal ends the process before.
#[derive(Debug)]
pub struct WorkDir {
    path: PathBuf,
    guard: Option<Child>,
    keep: bool,
}

impl WorkDir {
    /// Creates the folder `aicore-<tag>-...` in the system's temporary folder.
    pub fn new(tag: &str) -> io::Result<Self> {
        Self::create_in(&std::env::temp_dir(), &format!("aicore-{tag}"))
    }

    /// Creates the folder `<prefix>-...` in `parent`, and `parent` if needed.
    pub fn create_in(parent: &Path, prefix: &str) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("{prefix}-{pid}-{nanos}-{number}"));
        // The guard comes first, so that no moment is left without it.
        let work = Self {
            guard: spawn_guard(&path),
            path,
            keep: false,
        };
        fs::create_dir_all(&work.path)?;
        Ok(work)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Leaves the folder in place for the user.
    pub fn keep(&mut self) {
        self.keep = true;
        self.stop_guard();
    }

    fn stop_guard(&mut self) {
        if let Some(mut guard) = self.guard.take() {
            let _ = guard.kill();
            let _ = guard.wait();
        }
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
        self.stop_guard();
    }
}

/// Starts a shell that removes `path` when the other end of its standard input
/// closes. Only this process holds that end, so the system closes it whatever
/// ends this process. The shell has a process group of its own, so that Ctrl-C
/// and a signal to the whole group do not reach it. It tries again for a while,
/// because a compiler that still runs can add a file at the same time.
#[cfg(unix)]
fn spawn_guard(path: &Path) -> Option<Child> {
    use std::os::unix::process::CommandExt;

    const SCRIPT: &str = "read -r line
for try in 1 2 3 4 5 6 7 8 9 10; do
  rm -rf -- \"$0\" && break
  sleep 1
done";
    Command::new("/bin/sh")
        .args(["-c", SCRIPT])
        .arg(path)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

#[cfg(not(unix))]
fn spawn_guard(_path: &Path) -> Option<Child> {
    None
}
