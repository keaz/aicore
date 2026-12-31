//! Writes the files of a patch: all of them, or none.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{conflict, display_path, PatchConflict};

pub(super) struct FileWrite {
    pub path: PathBuf,
    /// The text that the patch is made for. Nothing for a new file.
    pub original: Option<String>,
    pub text: String,
    pub operation_index: usize,
}

/// A file with its new text next to it.
struct StagedWrite<'a> {
    file: &'a FileWrite,
    staged: PathBuf,
    backup: PathBuf,
}

/// `precondition` says whether the patch is still right. It runs before the first file is
/// staged, and again when only the renames are left.
pub(super) fn write_files(
    files: &[FileWrite],
    precondition: impl Fn() -> Result<(), Vec<PatchConflict>>,
) -> Result<(), Vec<PatchConflict>> {
    let mut staged = Vec::new();
    let mut new_folders = Vec::new();
    let one = |conflict| vec![conflict];
    let result = precondition()
        .and_then(|()| stage_all(files, &mut staged, &mut new_folders).map_err(one))
        .and_then(|()| {
            meanwhile(Step::Commit);
            precondition()
        })
        .and_then(|()| {
            files
                .iter()
                .try_for_each(FileWrite::check_unchanged)
                .map_err(one)
        })
        .and_then(|()| replace_all(&staged).map_err(one));
    for write in &staged {
        let _ = fs::remove_file(&write.staged);
    }
    if result.is_err() {
        for folder in new_folders.iter().rev() {
            let _ = fs::remove_dir(folder);
        }
    }
    result
}

fn stage_all<'a>(
    files: &'a [FileWrite],
    staged: &mut Vec<StagedWrite<'a>>,
    new_folders: &mut Vec<PathBuf>,
) -> Result<(), PatchConflict> {
    for file in files {
        file.check_unchanged()?;
        create_parent(&file.path, new_folders)
            .and_then(|()| {
                staged.push(StagedWrite {
                    file,
                    staged: peer_path(&file.path, "stage")?,
                    backup: peer_path(&file.path, "backup")?,
                });
                staged[staged.len() - 1].stage()
            })
            .map_err(|error| {
                file.conflict("write_prepare", format!("cannot write next to it: {error}"))
            })?;
    }
    Ok(())
}

fn replace_all(staged: &[StagedWrite]) -> Result<(), PatchConflict> {
    for (index, write) in staged.iter().enumerate() {
        let Err(error) = write.replace(index) else {
            continue;
        };
        let mut message = format!("cannot write {}: {error}", display_path(&write.file.path));
        for done in staged[..index].iter().rev() {
            if let Err(error) = done.restore() {
                let path = display_path(&done.file.path);
                message.push_str(&format!("; cannot put {path} back: {error}"));
            }
        }
        return Err(write.file.conflict("commit", message));
    }
    for write in staged {
        let _ = fs::remove_file(&write.backup);
    }
    Ok(())
}

impl FileWrite {
    fn conflict(&self, kind: &str, message: String) -> PatchConflict {
        conflict(self.operation_index, kind, message, Some(&self.path))
    }

    /// The file on the disk is the one that the patch is made for.
    fn check_unchanged(&self) -> Result<(), PatchConflict> {
        let path = display_path(&self.path);
        let message = match &self.original {
            None if fs::symlink_metadata(&self.path).is_err() => return Ok(()),
            None => format!("precondition failed: a file {path} is there now"),
            Some(original) => match fs::read_to_string(&self.path) {
                Ok(text) if text == *original => return Ok(()),
                Ok(_) => format!("precondition failed: the file {path} changed"),
                Err(error) => format!("precondition failed: cannot read {path}: {error}"),
            },
        };
        Err(self.conflict("precondition", message))
    }
}

impl StagedWrite<'_> {
    fn stage(&self) -> io::Result<()> {
        test_fault(Step::Stage(&self.file.path))?;
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&self.staged)?;
        file.write_all(self.file.text.as_bytes())?;
        file.sync_all()?;
        if self.file.original.is_some() {
            fs::set_permissions(&self.staged, fs::metadata(&self.file.path)?.permissions())?;
        }
        Ok(())
    }

    /// Changes nothing when it fails.
    fn replace(&self, index: usize) -> io::Result<()> {
        let path = &self.file.path;
        if self.file.original.is_none() {
            if fs::symlink_metadata(path).is_ok() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            return test_fault(Step::Replace(index)).and_then(|()| fs::rename(&self.staged, path));
        }
        meanwhile(Step::TakeAway(index));
        fs::rename(path, &self.backup)?;
        // Nobody finds the file at its path now, so this look at it is the last one.
        let result = self
            .check_backup()
            .and_then(|()| test_fault(Step::Replace(index)))
            .and_then(|()| fs::rename(&self.staged, path));
        let Err(error) = result else {
            return Ok(());
        };
        self.restore().map_err(|second| {
            let backup = display_path(&self.backup);
            io::Error::other(format!("{error}; its text is in {backup} now: {second}"))
        })?;
        Err(error)
    }

    fn check_backup(&self) -> io::Result<()> {
        match &self.file.original {
            Some(text) if fs::read(&self.backup)? != text.as_bytes() => {
                Err(io::Error::other("the file changed a moment ago"))
            }
            _ => Ok(()),
        }
    }

    /// Takes back [`Self::replace`].
    fn restore(&self) -> io::Result<()> {
        match self.file.original {
            Some(_) => fs::rename(&self.backup, &self.file.path),
            None => fs::remove_file(&self.file.path),
        }
    }
}

/// Creates the folder of a new file and adds what it creates to `new_folders`.
fn create_parent(path: &Path, new_folders: &mut Vec<PathBuf>) -> io::Result<()> {
    let parents = path.ancestors().skip(1);
    let missing: Vec<_> = parents.take_while(|folder| !folder.exists()).collect();
    for folder in missing.into_iter().rev() {
        fs::create_dir(folder)?;
        new_folders.push(folder.to_path_buf());
    }
    Ok(())
}

/// A free name in the folder of `target`, so that a rename to it stays in one file system.
fn peer_path(target: &Path, role: &str) -> io::Result<PathBuf> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let pid = std::process::id();
    for _ in 0..32 {
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = target.with_file_name(format!(".{name}.liyana-patch-{role}-{pid}-{number}.tmp"));
        if !path.exists() {
            return Ok(path);
        }
    }
    Err(io::Error::other("no free name for a temporary file"))
}

/// The steps in which a test can ask for a fault.
#[cfg_attr(not(test), allow(dead_code))]
enum Step<'a> {
    Stage(&'a Path),
    /// Before the last look at all files.
    Commit,
    /// Before a file gets its other name.
    TakeAway(usize),
    Replace(usize),
}

#[cfg(not(test))]
fn test_fault(_: Step) -> io::Result<()> {
    Ok(())
}

#[cfg(not(test))]
fn meanwhile(_: Step) {}

#[cfg(test)]
pub(super) enum Fault {
    Stage(PathBuf),
    /// Something else that happens before the last look at all files.
    Meanwhile(Box<dyn Fn()>),
    /// Something else that happens before the file with this index gets its other name.
    AtTheLastMoment(usize, Box<dyn Fn()>),
    Replace(usize),
}

#[cfg(test)]
thread_local! {
    static FAULT: std::cell::RefCell<Option<Fault>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn with_fault<T>(fault: Fault, run: impl FnOnce() -> T) -> T {
    FAULT.set(Some(fault));
    let output = run();
    FAULT.set(None);
    output
}

#[cfg(test)]
fn test_fault(step: Step) -> io::Result<()> {
    let is_fault = FAULT.with_borrow(|fault| match (fault, step) {
        (Some(Fault::Stage(path)), Step::Stage(at)) => path == at,
        (Some(Fault::Replace(index)), Step::Replace(at)) => *index == at,
        _ => false,
    });
    match is_fault {
        true => Err(io::Error::other("a fault of the test")),
        false => Ok(()),
    }
}

#[cfg(test)]
fn meanwhile(step: Step) {
    FAULT.with_borrow(|fault| match (fault, step) {
        (Some(Fault::Meanwhile(run)), Step::Commit) => run(),
        (Some(Fault::AtTheLastMoment(index, run)), Step::TakeAway(at)) if *index == at => run(),
        _ => (),
    });
}
