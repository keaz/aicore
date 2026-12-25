//! Finds the project that an input path belongs to.
//!
//! Every command that takes an entry file, a directory or `--project` uses this
//! search, so all ways to write one path name the same project.

use std::fs;
use std::path::{Component, Path, PathBuf};

const MANIFEST_NAME: &str = "aic.toml";

/// The project root for `path` (an entry file or a directory): the nearest
/// directory at or above it that holds `aic.toml`, see [`find_manifest_root`].
/// Without a manifest it is the directory of `path` itself.
///
/// The result keeps the form `path` is written in: absolute for an absolute
/// path, relative to the working directory otherwise (`..` for `main.aic`
/// inside `src/`). It is empty when it is the working directory and `path` does
/// not say `.` (`src/main.aic`). Paths can be joined to an empty root, but it
/// has to be opened through [`project_dir`].
pub fn find_project_root(path: &Path) -> PathBuf {
    find_manifest_root(path).unwrap_or_else(|| start_dir(path))
}

/// The nearest directory at or above `path` that holds `aic.toml`, in the form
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

/// The directory for files that the compiler can make again, or `None` for a path
/// outside any project.
pub fn package_cache_root(path: &Path) -> Option<PathBuf> {
    find_manifest_root(path).map(|root| root.join(".aic-cache"))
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

fn has_manifest(dir: &Path) -> bool {
    dir.join(MANIFEST_NAME).exists()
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
        write(app.join("aic.toml"));
        write(app.join("src/main.aic"));
        write(app.join("deps/util/aic.toml"));
        write(app.join("deps/util/src/main.aic"));

        for path in ["", "src", "src/main.aic", "src/not_written_yet.aic", "deps"] {
            assert_eq!(find_project_root(&app.join(path)), app, "{path}");
        }
        for path in ["deps/util", "deps/util/src/main.aic"] {
            assert_eq!(find_project_root(&app.join(path)), app.join("deps/util"));
        }
    }

    #[test]
    fn without_a_manifest_the_root_is_the_directory_of_the_path() {
        let dir = tempdir().expect("tempdir");
        write(dir.path().join("loose/main.aic"));
        let loose = dir.path().join("loose");

        assert_eq!(find_manifest_root(&loose.join("main.aic")), None);
        assert_eq!(find_project_root(&loose.join("main.aic")), loose);
        assert_eq!(find_project_root(&loose), loose);
        assert_eq!(
            find_project_root(Path::new("no-such-file.aic")),
            Path::new("")
        );
    }

    #[test]
    fn parent_directories_in_the_path_leave_the_project() {
        let dir = tempdir().expect("tempdir");
        let app = dir.path().join("app");
        write(app.join("aic.toml"));
        write(app.join("src/main.aic"));
        write(dir.path().join("other/main.aic"));

        // Every component before `..` is inside `app`, but the file is not.
        let outside = app.join("src/../../other/main.aic");
        assert_eq!(find_manifest_root(&outside), None);

        let inside = app.join("src/../src/main.aic");
        assert_eq!(find_project_root(&inside), app.join("src/.."));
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
            (format!("{project}/src/main.aic"), project.to_string()),
            (format!("./{project}/src/main.aic"), format!("./{project}")),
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
            write(base.join(project).join("aic.toml"));
            write(base.join(project).join("src/main.aic"));
        }
        symlink(base.join("vendor/src"), base.join("app/vendored")).expect("link into project");
        symlink(base.join("app/src"), base.join("src_link")).expect("link directory");
        symlink(base.join("app/src/main.aic"), base.join("entry.aic")).expect("link file");

        let root = |path: &str| find_project_root(&base.join(path));
        assert_eq!(root("app/vendored/main.aic"), base.join("app"));
        assert_eq!(root("src_link/main.aic"), base.join("app"));
        assert_eq!(root("entry.aic"), base.join("app"));
        // `..` after a link is the parent of the link's target.
        assert_eq!(
            root("app/vendored/../src/main.aic"),
            base.join("app/vendored/..")
        );
    }
}
