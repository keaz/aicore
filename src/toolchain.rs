//! Where the compiler finds `std`, and how a `std` gets installed.
//!
//! An installed compiler uses one folder for all projects, `~/.aic/toolchains/`
//! with its version. It never reads the source folder that it was built from,
//! because that one can have the `std` of another version. Only a compiler that
//! runs from its build folder, as in tests and with `cargo run`, uses the `std/`
//! next to its source.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use anyhow::Context;

pub const ENV_AIC_HOME: &str = "AIC_HOME";
pub const ENV_AIC_STD_ROOT: &str = "AIC_STD_ROOT";

/// The files of the std that this compiler was built with (`src/build.rs`).
pub(crate) const STD_FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/std_files.rs"));

/// The places that can have a `std`, besides the ones of a project.
#[derive(Debug, Clone, Default)]
struct Places {
    /// `AIC_STD_ROOT`.
    configured: Option<PathBuf>,
    /// The `std/` of the source folder, for a compiler that is not installed.
    source: Option<PathBuf>,
    /// The folder for all projects, for an installed compiler.
    shared: Option<PathBuf>,
}

impl Places {
    fn of_this_compiler() -> Self {
        let source = is_in_build_folder().then(source_std_root);
        let source = source.filter(|root| root.is_dir());
        let shared = match source {
            Some(_) => None,
            None => shared_std_root(),
        };
        Self {
            configured: configured_std_root(),
            source,
            shared,
        }
    }

    /// The folders in the order in which an import looks for its file.
    fn roots(&self, project_std: &Path) -> Vec<PathBuf> {
        let project_std = Some(project_std.to_path_buf());
        let roots = [&self.configured, &project_std, &self.source, &self.shared];
        let mut found = Vec::new();
        for root in roots.into_iter().flatten() {
            let root = canonical_or_self(root.clone());
            if !found.contains(&root) {
                found.push(root);
            }
        }
        found
    }

    fn file(&self, project_std: &Path, name: &str) -> anyhow::Result<Option<PathBuf>> {
        let find = || {
            let mut files = self.roots(project_std).into_iter().map(|it| it.join(name));
            files.find(|file| file.exists())
        };
        let is_known = STD_FILES.iter().any(|(known, _)| *known == name);
        let shared = self.shared.as_ref().filter(|_| is_known);
        let (None, Some(shared)) = (find(), shared) else {
            return Ok(find());
        };
        write_missing_std(shared)?;
        match find() {
            Some(file) => Ok(Some(file)),
            None => anyhow::bail!("{}; {RUN_SETUP}", not_of_this_compiler(shared)),
        }
    }

    fn for_tools(&self) -> anyhow::Result<PathBuf> {
        let mut existing = self.configured.iter().chain(&self.source);
        if let Some(root) = existing.find(|root| root.exists()) {
            return Ok(canonical_or_self(root.clone()));
        }
        let shared = self.shared.as_ref().with_context(no_place)?;
        write_missing_std(shared)?;
        Ok(canonical_or_self(shared.clone()))
    }

    fn other_std<'f>(
        &self,
        project_std: &Path,
        files: impl IntoIterator<Item = &'f Path>,
    ) -> Option<OtherStd> {
        let is = |place: &Option<PathBuf>, root: &Path| {
            let place = place.clone().map(canonical_or_self);
            place.is_some_and(|place| place == root)
        };
        let roots = self.roots(project_std);
        files.into_iter().find_map(|file| {
            let root = roots.iter().find(|root| file.starts_with(root))?;
            let mut known = STD_FILES.iter();
            let own = known.find(|(name, _)| root.join(name) == file);
            let help = if is(&self.shared, root) {
                RUN_SETUP
            } else if is(&self.configured, root) {
                "`AIC_STD_ROOT` names this folder: remove the variable, or give it the path of a standard library of this compiler"
            } else if is(&self.source, root) {
                "build the compiler again, because the `std/` in its source folder has changed"
            } else if own.is_none() {
                // A module that the project adds to `std`.
                return None;
            } else {
                "this folder replaces modules of the standard library: remove it when the project does not need modules of its own there"
            };
            let is_own = own.is_some_and(|(_, text)| {
                fs::read(file).is_ok_and(|found| found == text.as_bytes())
            });
            (!is_own).then(|| OtherStd {
                message: not_of_this_compiler(root),
                help,
            })
        })
    }
}

/// A `std` that a program uses, and that the compiler was not built with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherStd {
    pub message: String,
    pub help: &'static str,
}

const RUN_SETUP: &str = "run `aic setup` to install the standard library of this compiler";

fn not_of_this_compiler(root: &Path) -> String {
    let root = crate::machine_paths::normalize_separators_path(root);
    format!("the standard library in '{root}' does not belong to this compiler")
}

fn no_place() -> String {
    format!("cannot resolve global std install location; set {ENV_AIC_STD_ROOT} or {ENV_AIC_HOME}")
}

fn source_std_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("std")
}

/// Whether the running program is still where `cargo` built it. The tests and the
/// gates run copies of the compiler, which are in the build folder too.
fn is_in_build_folder() -> bool {
    static ANSWER: OnceLock<bool> = OnceLock::new();
    *ANSWER.get_or_init(|| {
        let folder = canonical_or_self(PathBuf::from(env!("AIC_BUILD_FOLDER")));
        env::current_exe().is_ok_and(|program| canonical_or_self(program).starts_with(folder))
    })
}

fn configured_std_root() -> Option<PathBuf> {
    non_empty_env(ENV_AIC_STD_ROOT)
        .map(PathBuf::from)
        .map(canonical_or_self)
}

pub(crate) fn aic_home_dir() -> Option<PathBuf> {
    if let Some(path) = non_empty_env(ENV_AIC_HOME) {
        return Some(canonical_or_self(PathBuf::from(path)));
    }

    env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| canonical_or_self(PathBuf::from(home).join(".aic")))
}

/// The `std` that all projects share.
fn shared_std_root() -> Option<PathBuf> {
    aic_home_dir().map(|home| {
        home.join("toolchains")
            .join(env!("CARGO_PKG_VERSION"))
            .join("std")
    })
}

/// The folders that can have modules of `std` for a project. `project_std` is
/// the one of the project itself.
pub fn std_import_roots(project_std: &Path) -> Vec<PathBuf> {
    Places::of_this_compiler().roots(project_std)
}

/// The file `name` of `std`. An installed compiler writes the shared `std` when
/// it is missing.
pub fn std_file(project_std: &Path, name: &str) -> anyhow::Result<Option<PathBuf>> {
    Places::of_this_compiler().file(project_std, name)
}

/// The std that a program without an own `std/` uses.
pub fn default_std_root_for_tools() -> anyhow::Result<PathBuf> {
    Places::of_this_compiler().for_tools()
}

/// The first `std` with one of `files` that this compiler was not built with. A
/// project can add modules to `std`, so only the ones that it replaces count.
pub fn other_std<'f>(
    project_std: &Path,
    files: impl IntoIterator<Item = &'f Path>,
) -> Option<OtherStd> {
    Places::of_this_compiler().other_std(project_std, files)
}

/// Writes the std of this compiler to `std_root_override`, or to the place where
/// an installed compiler looks for it.
pub fn install_std(std_root_override: Option<&Path>) -> anyhow::Result<PathBuf> {
    let destination = std_root_override
        .map(|path| canonical_or_self(path.to_path_buf()))
        .or_else(configured_std_root)
        .or_else(shared_std_root)
        .with_context(no_place)?;

    if canonical_or_self(source_std_root()) == destination {
        return Ok(destination);
    }

    if destination.is_file() {
        anyhow::bail!(
            "cannot install std into {} because it is a file",
            destination.display()
        );
    }

    if destination.exists() {
        if let Some(other) = file_of_no_std(&destination)? {
            anyhow::bail!(
                "cannot install std into {} because it has other files, for example {}; choose a folder for std alone",
                destination.display(),
                other.display()
            );
        }
    }
    replace_std(&destination)
        .with_context(|| format!("cannot install std into {}", destination.display()))?;
    Ok(destination)
}

/// Puts the std of this compiler in the place of `destination`. A program that
/// reads the folder now sees the old files or the new ones, never a part.
fn replace_std(destination: &Path) -> io::Result<()> {
    let new = write_std_next_to(destination)?;
    let replace = || {
        if destination.exists() {
            let old = next_to(destination)?;
            fs::rename(destination, &old)?;
            fs::remove_dir_all(&old)?;
        }
        fs::rename(&new, destination)
    };
    replace().inspect_err(|_| remove(&new))
}

/// Installs the std of this compiler when nothing is in `destination`.
fn write_missing_std(destination: &Path) -> anyhow::Result<()> {
    let has_files = || fs::read_dir(destination).is_ok_and(|mut it| it.next().is_some());
    if has_files() {
        return Ok(());
    }
    let written = write_std_next_to(destination)
        .and_then(|new| fs::rename(&new, destination).inspect_err(|_| remove(&new)));
    match written {
        // Another `aic` was faster.
        Err(_) if has_files() => Ok(()),
        written => written.with_context(|| {
            format!(
                "cannot write the standard library to {}; set {ENV_AIC_HOME} to a folder that `aic` can write to",
                destination.display()
            )
        }),
    }
}

/// Writes the std of this compiler to a new folder on the disk of `destination`.
/// The files are read-only, so that nobody changes them by accident, for example
/// in an editor that shows the source of a function.
fn write_std_next_to(destination: &Path) -> io::Result<PathBuf> {
    let folder = next_to(destination)?;
    fs::create_dir_all(&folder)?;
    let write = |(name, text): &(&str, &str)| {
        let file = folder.join(name);
        fs::write(&file, text)?;
        let mut permissions = fs::metadata(&file)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions)
    };
    let written = STD_FILES.iter().try_for_each(write);
    written.inspect_err(|_| remove(&folder))?;
    Ok(folder)
}

/// Removes the folder of a write that failed. The error of the write is the one to
/// report.
fn remove(folder: &Path) {
    let _ = fs::remove_dir_all(folder);
}

/// The path of a new folder next to `path`. No other call gives it.
fn next_to(path: &Path) -> io::Result<PathBuf> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let path = std::path::absolute(path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    loop {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let new = path.with_file_name(format!(".{name}.{}.{number}", process::id()));
        if !new.exists() {
            return Ok(new);
        }
    }
}

/// A file in `folder` that shows that the folder is not an installed std, which
/// has only `.aic` files with modules of `std`.
fn file_of_no_std(folder: &Path) -> anyhow::Result<Option<PathBuf>> {
    let mut entries = fs::read_dir(folder)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.path());
    for entry in entries {
        let is_std_file = entry.path().extension().is_some_and(|it| it == "aic")
            && fs::read_to_string(entry.path())
                .is_ok_and(|text| text.lines().any(|line| line.starts_with("module std.")));
        if !is_std_file && entry.file_name() != ".DS_Store" {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

fn canonical_or_self(path: PathBuf) -> PathBuf {
    fs::canonicalize(&path).unwrap_or(path)
}

fn non_empty_env(name: &str) -> Option<String> {
    let value = env::var(name).ok()?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{file_of_no_std, install_std, write_missing_std, Places, STD_FILES};
    use std::fs;
    use std::path::{Path, PathBuf};
    use tempfile::{tempdir, TempDir};

    /// `folder/<name>` with the module `std.io` that has `text`.
    fn std_with(folder: &TempDir, name: &str, text: &str) -> PathBuf {
        let root = folder.path().canonicalize().expect("path").join(name);
        fs::create_dir_all(&root).expect("make std");
        fs::write(root.join("io.aic"), format!("module std.io;\n{text}")).expect("write io");
        root
    }

    fn own_text(name: &str) -> &'static str {
        let mut files = STD_FILES.iter();
        files.find(|(it, _)| *it == name).expect("a file of std").1
    }

    #[test]
    fn an_import_looks_in_the_places_in_their_order() {
        let folder = tempdir().expect("tempdir");
        let [configured, project, source, shared] =
            ["configured", "project", "source", "shared"].map(|it| std_with(&folder, it, ""));
        let mut places = Places {
            configured: Some(configured.clone()),
            source: None,
            shared: Some(shared.clone()),
        };
        let roots = places.roots(&project);
        assert_eq!(roots, [configured.clone(), project.clone(), shared.clone()]);
        let file = places.file(&project, "io.aic").expect("file");
        assert_eq!(file, Some(configured.join("io.aic")));
        assert_eq!(places.for_tools().expect("std"), configured);

        places.configured = None;
        let file = places.file(&project, "io.aic").expect("file");
        assert_eq!(file, Some(project.join("io.aic")));
        let file = places.file(&folder.path().join("none"), "io.aic");
        assert_eq!(file.expect("file"), Some(shared.join("io.aic")));
        assert_eq!(places.for_tools().expect("std"), shared);

        // A compiler in its build folder does not know the shared folder.
        let places = Places {
            source: Some(source.clone()),
            ..Places::default()
        };
        assert_eq!(places.roots(&project), [project, source.clone()]);
        assert_eq!(places.for_tools().expect("std"), source);
        // Two places can be one folder.
        assert_eq!(places.roots(&source), [source]);
    }

    /// This program is in the build folder, so it uses the `std` of the source.
    #[test]
    fn a_test_uses_the_std_of_the_source_folder() {
        let places = Places::of_this_compiler();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
        assert_eq!(places.source, Some(source));
        assert_eq!(places.shared, None);
    }

    #[test]
    fn a_missing_shared_std_gets_written() {
        let folder = tempdir().expect("tempdir");
        let shared = folder.path().join("home/toolchains/1/std");
        let project = folder.path().join("project/std");
        let places = Places {
            shared: Some(shared.clone()),
            ..Places::default()
        };
        // A module that no `std` has is no reason to write one.
        let file = places.file(&project, "nothing.aic").expect("file");
        assert_eq!(file, None);
        assert!(!shared.exists());

        let file = places.file(&project, "io.aic").expect("file").expect("io");
        assert_eq!(fs::read_to_string(&file).expect("read"), own_text("io.aic"));
        assert!(fs::metadata(&file).expect("file").permissions().readonly());
        let files = fs::read_dir(&shared).expect("std").count();
        assert_eq!(files, STD_FILES.len());
        let around = fs::read_dir(shared.parent().expect("folder"));
        assert_eq!(around.expect("folder").count(), 1);
    }

    #[test]
    fn several_compilers_can_write_the_shared_std_at_once() {
        let folder = tempdir().expect("tempdir");
        let shared = folder.path().join("home/std");
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| write_missing_std(&shared).expect("write std"));
            }
        });
        let files = fs::read_dir(&shared).expect("std").count();
        assert_eq!(files, STD_FILES.len());
        let around = fs::read_dir(folder.path().join("home")).expect("folder");
        assert_eq!(around.count(), 1);
    }

    #[test]
    fn an_older_shared_std_stays_and_the_error_names_it() {
        let folder = tempdir().expect("tempdir");
        let shared = std_with(&folder, "shared", "");
        let project = folder.path().join("project/std");
        let places = Places {
            shared: Some(shared.clone()),
            ..Places::default()
        };
        // It has no `math.aic`.
        let error = places.file(&project, "math.aic").expect_err("no file");
        let error = error.to_string();
        assert!(
            error.contains("does not belong to this compiler"),
            "{error}"
        );
        assert!(error.contains("run `aic setup`"), "{error}");
        assert_eq!(fs::read_dir(&shared).expect("std").count(), 1);
    }

    #[test]
    fn a_folder_that_nobody_can_write_gives_the_reason() {
        let folder = tempdir().expect("tempdir");
        let file = folder.path().join("file");
        fs::write(&file, "text").expect("write file");
        let places = Places {
            shared: Some(file.join("std")),
            ..Places::default()
        };
        let error = places.file(folder.path(), "io.aic").expect_err("no folder");
        let error = format!("{error:#}");
        assert!(
            error.contains("cannot write the standard library"),
            "{error}"
        );
        assert!(error.contains("AIC_HOME"), "{error}");
    }

    #[test]
    fn each_std_of_another_compiler_gets_a_message() {
        let folder = tempdir().expect("tempdir");
        let [old, own] = ["old", "own"].map(|it| std_with(&folder, it, "// Old.\n"));
        fs::write(own.join("io.aic"), own_text("io.aic")).expect("write io");
        let project = folder.path().join("project/std");
        let help = |places: Places, project: &Path, file: &Path| {
            let found = places.other_std(project, [file]);
            found.map(|it| {
                let message = "does not belong to this compiler";
                assert!(it.message.contains(message), "{}", it.message);
                it.help
            })
        };
        let place = |root: &Path| Some(root.to_path_buf());
        let configured = |root: &Path| Places {
            configured: place(root),
            ..Places::default()
        };
        let source = |root: &Path| Places {
            source: place(root),
            ..Places::default()
        };
        let shared = |root: &Path| Places {
            shared: place(root),
            ..Places::default()
        };
        let io = old.join("io.aic");
        for (places, expected) in [
            (configured(&old), "AIC_STD_ROOT"),
            (source(&old), "build the compiler again"),
            (shared(&old), "aic setup"),
        ] {
            let found = help(places.clone(), &project, &io).expect("a message");
            assert!(found.contains(expected), "{found}");
            // A module that the compiler does not know is of another one too.
            let new = old.join("new.aic");
            assert_eq!(help(places, &project, &new), Some(found));
        }
        for places in [configured(&own), source(&own), shared(&own)] {
            assert_eq!(help(places, &project, &own.join("io.aic")), None);
        }

        // A project can add modules, but not replace one without a message.
        let none = Places::default;
        let found = help(none(), &old, &io).expect("a message");
        assert!(found.contains("replaces modules"), "{found}");
        assert_eq!(help(none(), &old, &old.join("new.aic")), None);
        assert_eq!(help(none(), &own, &own.join("io.aic")), None);
        // A file of the project is no file of `std`.
        assert_eq!(help(none(), &old, &folder.path().join("main.aic")), None);
    }

    #[test]
    fn setup_replaces_read_only_files_and_no_other_folder() {
        let folder = tempdir().expect("tempdir");
        let destination = std_with(&folder, "toolchain/std", "// Old.\n");
        let io = destination.join("io.aic");
        for _ in 0..2 {
            let installed = install_std(Some(&destination)).expect("install std");
            assert_eq!(installed, destination);
            assert_eq!(fs::read_to_string(&io).expect("io"), own_text("io.aic"));
            assert!(fs::metadata(&io).expect("io").permissions().readonly());
        }
        let around = fs::read_dir(destination.parent().expect("folder"));
        assert_eq!(around.expect("folder").count(), 1);

        let project = folder.path().join("project");
        fs::create_dir_all(&project).expect("make project");
        fs::write(project.join("main.aic"), "module app.main;\n").expect("write main");
        assert!(file_of_no_std(&project).expect("folder").is_some());
        assert!(install_std(Some(&project)).is_err());
        assert!(project.join("main.aic").exists());
    }
}
