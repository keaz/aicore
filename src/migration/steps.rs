//! Writes a plan to the disk, so that it is there as a whole or not at all.
//!
//! The steps are in a file of the project before the first one starts. A step that fails takes
//! back the ones before it. After a crash, the next run finds the file and does the same.

use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};

/// The file with the steps of a run that did not end.
const JOURNAL: &str = ".liyana-migration";
const JOURNAL_VERSION: u32 = 1;

/// The paths start at the folder of the journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Step {
    Write {
        path: PathBuf,
        before: String,
        after: String,
    },
    Move {
        from: PathBuf,
        to: PathBuf,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    schema_version: u32,
    steps: Vec<Step>,
}

/// Does all `steps`, whose paths are absolute, or none of them. A step that fails did nothing.
pub(super) fn apply(steps: Vec<Step>) -> anyhow::Result<()> {
    if steps.is_empty() {
        return Ok(());
    }
    let (folder, steps) = from_shared_folder(steps)?;
    let journal = start(&folder, &steps)?;
    for (index, step) in steps.iter().enumerate() {
        let Err(error) = step.run(&folder) else {
            continue;
        };
        let undone = undo(&folder, &steps[..index]);
        return Err(match undone.and_then(|()| Ok(fs::remove_file(&journal)?)) {
            Ok(()) => error.context("the migration failed, and no file is changed"),
            Err(left) => error.context(format!(
                "the migration failed, and these files have to be put back by hand: {left:#}. \
                 `{}` has their old names and texts",
                journal.display()
            )),
        });
    }
    fs::remove_file(&journal).with_context(|| format!("failed to delete {}", journal.display()))
}

/// The file that an interrupted run left for the project of `path`.
pub(super) fn interrupted(path: &Path) -> Option<PathBuf> {
    let path = fs::canonicalize(path).ok()?;
    let mut files = path.ancestors().map(|folder| folder.join(JOURNAL));
    files.find(|file| file.is_file())
}

/// Takes back what an interrupted run did.
pub(super) fn recover(journal: &Path) -> anyhow::Result<()> {
    let shown = journal.display();
    let text = fs::read_to_string(journal).with_context(|| format!("failed to read {shown}"))?;
    let found: Journal =
        serde_json::from_str(&text).with_context(|| format!("failed to read {shown}"))?;
    if found.schema_version != JOURNAL_VERSION {
        bail!("{shown} is from another version of `liyana`; run that one again");
    }
    let folder = journal.parent().unwrap_or(Path::new("."));
    undo(folder, &found.steps).with_context(|| {
        format!(
            "an earlier run of `liyana migrate` was interrupted, and files changed since then. \
             Put them back as `{shown}` says, and delete it"
        )
    })?;
    fs::remove_file(journal).with_context(|| format!("failed to delete {shown}"))
}

/// The nearest folder with all files, and the steps from there.
fn from_shared_folder(steps: Vec<Step>) -> anyhow::Result<(PathBuf, Vec<Step>)> {
    let folder_of = |step: &Step| {
        let (Step::Write { path, .. } | Step::Move { from: path, .. }) = step;
        path.parent().unwrap_or(Path::new("/")).to_path_buf()
    };
    let mut folder = steps.first().map(folder_of).unwrap_or_default();
    for step in &steps {
        while !folder_of(step).starts_with(&folder) {
            if !folder.pop() {
                bail!("the files have no folder in common");
            }
        }
    }
    let inside = |path: PathBuf| anyhow::Ok(path.strip_prefix(&folder)?.to_path_buf());
    let steps = steps.into_iter().map(|step| {
        Ok(match step {
            Step::Write {
                path,
                before,
                after,
            } => Step::Write {
                path: inside(path)?,
                before,
                after,
            },
            Step::Move { from, to } => Step::Move {
                from: inside(from)?,
                to: inside(to)?,
            },
        })
    });
    let steps = steps.collect::<anyhow::Result<_>>()?;
    Ok((folder, steps))
}

fn start(folder: &Path, steps: &[Step]) -> anyhow::Result<PathBuf> {
    let journal = folder.join(JOURNAL);
    let text = serde_json::to_string_pretty(&Journal {
        schema_version: JOURNAL_VERSION,
        steps: steps.to_vec(),
    })?;
    replace(&journal, &text).with_context(|| format!("failed to write {}", journal.display()))?;
    Ok(journal)
}

fn undo(folder: &Path, steps: &[Step]) -> anyhow::Result<()> {
    let mut left = Vec::new();
    for step in steps.iter().rev() {
        if let Err(error) = step.undo(folder) {
            left.push(format!("{error:#}"));
        }
    }
    if left.is_empty() {
        return Ok(());
    }
    bail!(left.join("; "))
}

impl Step {
    fn run(&self, folder: &Path) -> anyhow::Result<()> {
        match self {
            Self::Write {
                path,
                before,
                after,
            } => {
                let path = folder.join(path);
                if read(&path)? != *before {
                    bail!("{} changed while the command was running", path.display());
                }
                replace(&path, after).with_context(|| format!("failed to write {}", path.display()))
            }
            Self::Move { from, to } => {
                let (from, to) = (folder.join(from), folder.join(to));
                if is_there(&to) {
                    bail!("{} is there already", to.display());
                }
                rename(&from, &to)
            }
        }
    }

    /// Does nothing for a step that did not run.
    fn undo(&self, folder: &Path) -> anyhow::Result<()> {
        match self {
            Self::Write {
                path,
                before,
                after,
            } => {
                let path = folder.join(path);
                let text = read(&path)?;
                if text == *before {
                    return Ok(());
                }
                if text != *after {
                    bail!("{} has another text now", path.display());
                }
                replace(&path, before)
                    .with_context(|| format!("failed to write {}", path.display()))
            }
            Self::Move { from, to } => {
                let (from, to) = (folder.join(from), folder.join(to));
                match (is_there(&from), is_there(&to)) {
                    (true, false) => Ok(()),
                    (false, true) => rename(&to, &from),
                    (true, true) => bail!("{} and {} are there", from.display(), to.display()),
                    (false, false) => bail!("{} is gone", to.display()),
                }
            }
        }
    }
}

/// Also for a link to a file that does not exist.
pub(super) fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn read(path: &Path) -> anyhow::Result<String> {
    fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
}

fn rename(from: &Path, to: &Path) -> anyhow::Result<()> {
    let names = || format!("failed to move {} to {}", from.display(), to.display());
    fs::rename(from, to).with_context(names)
}

/// Writes the text in one step, so a crash leaves the old one or the new one. A link stays, and
/// so do the permissions.
fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let new = path.with_file_name(format!(".{name}.{}", std::process::id()));
    let write = || {
        let mut file = File::create(&new)?;
        file.write_all(text.as_bytes())?;
        if let Ok(old) = fs::metadata(&path) {
            file.set_permissions(old.permissions())?;
        }
        file.sync_all()?;
        fs::rename(&new, &path)
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&new);
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use tempfile::{tempdir, TempDir};

    use super::*;

    fn project() -> (TempDir, PathBuf, Vec<Step>) {
        let folder = tempdir().expect("tempdir");
        let root = fs::canonicalize(folder.path()).expect("a folder");
        fs::create_dir(root.join("src")).expect("mkdir");
        for (name, text) in [
            ("aic.toml", "old"),
            ("src/a.aic", "first"),
            ("src/b.aic", "b"),
        ] {
            fs::write(root.join(name), text).expect("write");
        }
        let write = |path: &str, before: &str, after: &str| Step::Write {
            path: root.join(path),
            before: before.to_string(),
            after: after.to_string(),
        };
        let rename = |from: &str, to: &str| Step::Move {
            from: root.join(from),
            to: root.join(to),
        };
        let steps = vec![
            write("aic.toml", "old", "new"),
            write("src/a.aic", "first", "second"),
            rename("aic.toml", "liyana.toml"),
            rename("src/a.aic", "src/a.liy"),
            rename("src/b.aic", "src/b.liy"),
        ];
        (folder, root, steps)
    }

    fn files(root: &Path) -> BTreeMap<String, String> {
        let folders = [root.to_path_buf(), root.join("src")];
        let entries = folders
            .iter()
            .flat_map(|it| fs::read_dir(it).expect("read"));
        let paths = entries.map(|entry| entry.expect("entry").path());
        let texts = paths.filter(|path| path.is_file()).map(|path| {
            let name = path.strip_prefix(root).expect("inside").to_string_lossy();
            (name.into_owned(), fs::read_to_string(&path).expect("text"))
        });
        texts.collect()
    }

    #[test]
    fn all_steps_are_done() {
        let (_folder, root, steps) = project();
        apply(steps).expect("apply");
        let expected = [
            ("liyana.toml", "new"),
            ("src/a.liy", "second"),
            ("src/b.liy", "b"),
        ];
        let expected = expected.map(|(name, text)| (name.to_string(), text.to_string()));
        assert_eq!(files(&root), BTreeMap::from(expected));
        assert_eq!(interrupted(&root), None);
    }

    #[test]
    fn a_run_that_stops_after_any_step_is_taken_back() {
        for done in 0..=5 {
            let (_folder, root, steps) = project();
            let before = files(&root);
            let (folder, steps) = from_shared_folder(steps).expect("steps");
            assert_eq!(folder, root);
            start(&folder, &steps).expect("start");
            for step in &steps[..done] {
                step.run(&folder).expect("a step");
            }
            let journal = interrupted(&root.join("src")).expect("a journal");
            recover(&journal).expect("recover");
            assert_eq!(files(&root), before, "{done}");
        }
    }

    #[test]
    fn a_step_that_fails_takes_back_the_ones_before() {
        let (_folder, root, steps) = project();
        fs::write(root.join("src/b.liy"), "of the user").expect("write");
        let before = files(&root);
        let error = format!("{:#}", apply(steps).expect_err("an error"));
        assert!(error.contains("no file is changed"), "{error}");
        assert!(error.contains("b.liy is there already"), "{error}");
        assert_eq!(files(&root), before);

        let (_folder, root, steps) = project();
        fs::write(root.join("src/a.aic"), "of the user").expect("write");
        let before = files(&root);
        apply(steps).expect_err("an error");
        assert_eq!(files(&root), before);
    }

    #[test]
    fn a_change_after_the_interruption_is_not_lost() {
        let (_folder, root, steps) = project();
        let (folder, steps) = from_shared_folder(steps).expect("steps");
        start(&folder, &steps).expect("start");
        for step in &steps {
            step.run(&folder).expect("a step");
        }
        fs::write(root.join("src/a.liy"), "of the user").expect("write");
        let journal = interrupted(&root).expect("a journal");
        let error = format!("{:#}", recover(&journal).expect_err("an error"));
        assert!(error.contains("src/a.aic has another text now"), "{error}");
        assert_eq!(files(&root)["src/a.aic"], "of the user");
        assert!(journal.is_file());

        fs::write(root.join("src/a.aic"), "first").expect("write");
        recover(&journal).expect("recover");
        assert_eq!(files(&root)["aic.toml"], "old");
    }

    #[cfg(unix)]
    #[test]
    fn a_text_keeps_its_permissions_and_its_link() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let folder = tempdir().expect("tempdir");
        let (file, link) = (folder.path().join("a"), folder.path().join("b"));
        fs::write(&file, "old").expect("write");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).expect("chmod");
        symlink("a", &link).expect("link");
        replace(&link, "new").expect("replace");
        assert_eq!(fs::read_to_string(&file).expect("read"), "new");
        let mode = fs::metadata(&file).expect("metadata").permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
        assert!(link.is_symlink());
    }
}
