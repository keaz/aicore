//! Finds the project that an input path belongs to.
//!
//! Every command that takes an entry file, a directory or `--project` uses this
//! search, so all ways to write one path name the same project.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::package_workflow::read_manifest;
use crate::project_files::{ProjectFile, CACHE_FOLDER};

/// The project root for `path` (an entry file or a directory): the nearest
/// directory at or above it that holds a `liyana.toml`, see [`find_manifest_root`].
/// Without a manifest it is the directory of `path` itself.
///
/// The result keeps the form `path` is written in: absolute for an absolute
/// path, relative to the working directory otherwise (`..` for `main.liy`
/// inside `src/`). It is empty when it is the working directory and `path` does
/// not say `.` (`src/main.liy`). Paths can be joined to an empty root, but it
/// has to be opened through [`project_dir`].
pub fn find_project_root(path: &Path) -> PathBuf {
    find_manifest_root(path).unwrap_or_else(|| start_dir(path))
}

/// The nearest directory at or above `path` that holds a manifest, in the form
/// [`find_project_root`] documents, or `None` for a path outside any project.
///
/// The search follows the path as written, then the working directory, so a
/// symlinked source directory belongs to the project it is linked into. Only
/// when that finds no manifest is the search repeated from the real path of
/// `path`, with every symlink resolved.
pub fn find_manifest_root(path: &Path) -> Option<PathBuf> {
    let mut dir = Some(start_dir(path));
    while let Some(current) = dir {
        if has_manifest(&current) {
            return Some(current);
        }
        dir = parent_dir(&current);
    }
    fs::canonicalize(project_dir(path))
        .ok()?
        .ancestors()
        .find(|dir| has_manifest(dir))
        .map(Path::to_path_buf)
}

/// The path of `file` in a message or a report. It starts at the folder `root`, which has
/// no symlinks. A file of another package has the name of its package in front. The path
/// never has the other folders of this computer.
pub fn shown_path(file: &Path, root: &Path) -> String {
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let of_package = || {
        let folder = find_manifest_root(&file)?;
        let manifest = read_manifest(&folder).ok().flatten();
        let name = match manifest {
            Some(manifest) => manifest.package_name.into(),
            None => folder.file_name()?.to_os_string(),
        };
        Some(Path::new(&name).join(file.strip_prefix(&folder).ok()?))
    };
    let own = file.strip_prefix(root).ok().map(Path::to_path_buf);
    let shown = own.or_else(of_package);
    let shown = shown.unwrap_or_else(|| file.file_name().unwrap_or_default().into());
    let parts = shown.components().filter_map(|part| match part {
        Component::Normal(name) => Some(name.to_string_lossy()),
        _ => None,
    });
    parts.collect::<Vec<_>>().join("/")
}

/// The directory for files that the compiler can make again, or `None` for a path
/// outside any project.
pub fn package_cache_root(path: &Path) -> Option<PathBuf> {
    find_manifest_root(path).map(|root| root.join(CACHE_FOLDER))
}

/// The directory to open for a project root: an empty root is the working
/// directory.
pub fn project_dir(root: &Path) -> &Path {
    if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    }
}

/// Serialize cooperating local publishers. The lock file stays in place across
/// transactions. Removing it would allow another process to lock a different
/// inode. Closing the descriptor (including on process exit) releases the lock.
pub(crate) fn writer_guard(root: &Path) -> anyhow::Result<fs::File> {
    let guard = publisher_guard(root)?;
    crate::session::require_clean(root)?;
    Ok(guard)
}

/// Only publication and explicit recovery may enter an interrupted transaction.
pub(crate) fn publisher_guard(root: &Path) -> anyhow::Result<fs::File> {
    let folder = crate::session::sessions_root(root);
    anyhow::ensure!(
        !folder.is_symlink() && !folder.join(".writer.lock").is_symlink(),
        "the session registry and its lock must be local to the project"
    );
    fs::create_dir_all(&folder)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(".writer.lock"))?;
    lock_session_file(file, false)
}

/// Preview must not create even an empty registry. Once there is a writer
/// lock file, hold a shared lock throughout a consistent read.
pub(crate) fn session_reader(root: &Path) -> anyhow::Result<Option<fs::File>> {
    let guard = match fs::File::open(crate::session::sessions_root(root).join(".writer.lock")) {
        Ok(file) => Some(lock_session_file(file, true)?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    crate::session::require_clean(root)?;
    Ok(guard)
}

fn lock_session_file(file: fs::File, shared: bool) -> anyhow::Result<fs::File> {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    loop {
        match if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        } {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(fs::TryLockError::WouldBlock) => anyhow::bail!(
                "project writer is busy. Retry after the current transaction completes"
            ),
            Err(fs::TryLockError::Error(err)) => return Err(err.into()),
        }
    }
}

/// Creates `dir` for files that the compiler can make again. The `.gitignore` in it
/// hides them from git, also in a project that has no rule for them.
pub fn create_ignored_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let rules = dir.join(".gitignore");
    if !rules.exists() {
        fs::write(rules, "*\n")?;
    }
    Ok(())
}

/// The path that leads from the directory `dir` to `path`, `.` for `dir` itself.
/// Both must exist. On Windows a path on another drive stays absolute.
pub fn relative_path(dir: &Path, path: &Path) -> io::Result<PathBuf> {
    let dir = fs::canonicalize(project_dir(dir))?;
    // A file keeps its name when it is a link.
    let path = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !path.is_dir() => {
            fs::canonicalize(project_dir(parent))?.join(name)
        }
        _ => fs::canonicalize(project_dir(path))?,
    };
    let (from, to): (Vec<_>, Vec<_>) = (dir.components().collect(), path.components().collect());
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    if shared == 0 {
        return Ok(path);
    }
    let up = from[shared..].iter().map(|_| Component::ParentDir);
    let relative: PathBuf = up.chain(to[shared..].iter().copied()).collect();
    Ok(if relative.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        relative
    })
}

/// [`relative_path`] from the root of the project to `path`, with `/` between the
/// parts. It is the same text on each machine and for each way to write `path`.
pub fn path_in_project(path: &Path) -> io::Result<String> {
    let relative = relative_path(&find_project_root(path), path)?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

pub(crate) fn has_manifest(dir: &Path) -> bool {
    ProjectFile::Manifest.find(dir).is_some()
}

fn start_dir(path: &Path) -> PathBuf {
    if path.is_dir() {
        return path.to_path_buf();
    }
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// The parent of a directory, also when the written path has none left.
///
/// `Path::parent` only drops the last component: it turns `src` into an empty
/// path and stops there, and it turns `../..` into `..`, which is a child.
fn parent_dir(dir: &Path) -> Option<PathBuf> {
    match dir.components().next_back() {
        Some(Component::Normal(_)) => dir.parent().map(Path::to_path_buf),
        Some(Component::RootDir | Component::Prefix(_)) => None,
        last => {
            // Stop at the filesystem root, where `..` is the root again.
            fs::canonicalize(project_dir(dir)).ok()?.parent()?;
            Some(match last {
                Some(Component::ParentDir) => dir.join(".."),
                _ => PathBuf::from(".."),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write(path: PathBuf) {
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, "").expect("write file");
    }

    #[test]
    fn nearest_manifest_above_a_file_or_directory_wins() {
        let dir = tempdir().expect("tempdir");
        let app = dir.path().join("app");
        write(app.join("liyana.toml"));
        write(app.join("src/main.liy"));
        write(app.join("deps/util/liyana.toml"));
        write(app.join("deps/util/src/main.liy"));

        for path in ["", "src", "src/main.liy", "src/not_written_yet.liy", "deps"] {
            assert_eq!(find_project_root(&app.join(path)), app, "{path}");
        }
        for path in ["deps/util", "deps/util/src/main.liy"] {
            assert_eq!(find_project_root(&app.join(path)), app.join("deps/util"));
        }
    }

    #[test]
    fn without_a_manifest_the_root_is_the_directory_of_the_path() {
        let dir = tempdir().expect("tempdir");
        write(dir.path().join("loose/main.liy"));
        let loose = dir.path().join("loose");

        assert_eq!(find_manifest_root(&loose.join("main.liy")), None);
        assert_eq!(find_project_root(&loose.join("main.liy")), loose);
        assert_eq!(find_project_root(&loose), loose);
        assert_eq!(
            find_project_root(Path::new("no-such-file.liy")),
            Path::new("")
        );
    }

    #[test]
    fn parent_directories_in_the_path_leave_the_project() {
        let dir = tempdir().expect("tempdir");
        let app = dir.path().join("app");
        write(app.join("liyana.toml"));
        write(app.join("src/main.liy"));
        write(dir.path().join("other/main.liy"));

        // Every component before `..` is inside `app`, but the file is not.
        let outside = app.join("src/../../other/main.liy");
        assert_eq!(find_manifest_root(&outside), None);

        let inside = app.join("src/../src/main.liy");
        assert_eq!(find_project_root(&inside), app.join("src/.."));
    }

    #[test]
    fn a_relative_path_leads_from_the_directory_to_the_file() {
        let dir = tempdir().expect("tempdir");
        let app = dir.path().join("app");
        write(app.join("liyana.toml"));
        write(app.join("src/main.liy"));
        write(dir.path().join("out/build.json"));

        for (from, to, expected) in [
            ("app", "app/src/main.liy", "src/main.liy"),
            ("app/src", "app/src/../src/main.liy", "main.liy"),
            ("out", "app/src/main.liy", "../app/src/main.liy"),
            ("app/src", "out/build.json", "../../out/build.json"),
            ("app", "app", "."),
            ("app/src", "app", ".."),
        ] {
            let found = relative_path(&dir.path().join(from), &dir.path().join(to));
            assert_eq!(found.expect(to), Path::new(expected), "{from} {to}");
        }
        assert!(relative_path(&app, &app.join("missing/file")).is_err());

        // The tests run in the package directory.
        let text = |path: &str| path_in_project(Path::new(path)).expect(path);
        let main = "examples/core/shared_import_tails/src/main.liy";
        assert_eq!(text(main), "src/main.liy");
        let whole = std::env::current_dir().expect("directory").join(main);
        assert_eq!(path_in_project(&whole).expect("absolute"), "src/main.liy");
        assert_eq!(text("examples/core/shared_import_tails"), ".");
    }

    #[test]
    fn an_ignored_directory_keeps_the_rules_that_it_has() {
        let dir = tempdir().expect("tempdir");
        let ignored = dir.path().join("a/b");
        create_ignored_dir(&ignored).expect("create");
        let rules = ignored.join(".gitignore");
        assert_eq!(fs::read_to_string(&rules).expect("read"), "*\n");
        fs::write(&rules, "*.tmp\n").expect("write");
        create_ignored_dir(&ignored).expect("create again");
        assert_eq!(fs::read_to_string(&rules).expect("read"), "*.tmp\n");
    }

    #[test]
    fn relative_paths_continue_above_the_working_directory() {
        // Tests run in the package directory, where `src` exists.
        for (dir, parent) in [
            ("src", Some("")),
            ("", Some("..")),
            (".", Some("..")),
            ("..", Some("../..")),
            ("./src", Some(".")),
            ("src/..", Some("src/../..")),
            ("../src", Some("..")),
        ] {
            assert_eq!(
                parent_dir(Path::new(dir)).as_deref(),
                parent.map(Path::new),
                "{dir:?}"
            );
        }

        let mut dir = Some(PathBuf::new());
        let mut steps = 0;
        while let Some(current) = dir {
            steps += 1;
            assert!(steps < 200, "the walk must stop at the filesystem root");
            dir = parent_dir(&current);
        }
        let depth = std::env::current_dir()
            .expect("working directory")
            .ancestors()
            .count();
        assert_eq!(steps, depth, "every ancestor is visited once");
    }

    #[test]
    fn relative_results_keep_the_written_form() {
        let project = "examples/core/shared_import_tails";
        for (path, root) in [
            (format!("{project}/src/main.liy"), project.to_string()),
            (format!("./{project}/src/main.liy"), format!("./{project}")),
            (format!("{project}/src/text"), project.to_string()),
        ] {
            assert_eq!(find_project_root(Path::new(&path)), Path::new(&root));
        }
        assert_eq!(project_dir(Path::new("")), Path::new("."));
        assert_eq!(project_dir(Path::new("app")), Path::new("app"));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_followed_only_when_the_written_path_has_no_project() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().expect("tempdir");
        let base = fs::canonicalize(dir.path()).expect("canonical tempdir");
        for project in ["app", "vendor"] {
            write(base.join(project).join("liyana.toml"));
            write(base.join(project).join("src/main.liy"));
        }
        symlink(base.join("vendor/src"), base.join("app/vendored")).expect("link into project");
        symlink(base.join("app/src"), base.join("src_link")).expect("link directory");
        symlink(base.join("app/src/main.liy"), base.join("entry.liy")).expect("link file");

        let root = |path: &str| find_project_root(&base.join(path));
        assert_eq!(root("app/vendored/main.liy"), base.join("app"));
        assert_eq!(root("src_link/main.liy"), base.join("app"));
        assert_eq!(root("entry.liy"), base.join("app"));
        // `..` after a link is the parent of the link's target.
        assert_eq!(
            root("app/vendored/../src/main.liy"),
            base.join("app/vendored/..")
        );
    }
}
