//! Where the compiler finds `std`, and how a `std` gets installed.
//!
//! An installed compiler uses one folder for all projects, `~/.liyana/toolchains/`
//! with its version. It never reads the source folder that it was built from,
//! because that one can have the `std` of another version. Only a compiler that
//! runs from its build folder, as in tests and with `cargo run`, uses the `std/`
//! next to its source, and never the one of an installed compiler.
//!
//! A module of `std` has rights that no other module has: it calls intrinsics and
//! makes values out of addresses. So the place of a file decides, and not the name
//! of its module: a folder of a project or of a package is never a `std`.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use anyhow::Context;
use sha2::{Digest, Sha256};

use crate::settings;
use crate::source_files::{is_source, names_of, without_ending};

pub const ENV_HOME: &str = "LIYANA_HOME";
pub const ENV_STD_ROOT: &str = "LIYANA_STD_ROOT";

/// The files of the std that this compiler was built with (`src/build.rs`).
pub(crate) const STD_FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/std_files.rs"));

/// The places that can have a `std`.
#[derive(Debug, Clone, Default)]
struct Places {
    /// `LIYANA_STD_ROOT`.
    configured: Option<PathBuf>,
    /// The `std/` of the source folder, for a compiler that is not installed.
    source: Option<PathBuf>,
    /// The same, when that folder does not exist any more.
    lost: Option<PathBuf>,
    /// The folder for all projects, for an installed compiler.
    shared: Option<PathBuf>,
}

impl Places {
    fn of_this_compiler() -> Self {
        let source = is_in_build_folder().then(source_std_root);
        Self {
            configured: configured_std_root(),
            ..Self::besides_configured(source, shared_std_root())
        }
    }

    /// The places of a compiler that is not installed when `source` has the `std/` of its
    /// source folder. It must not take the `shared` one instead when that folder is gone:
    /// the `std` of an installed compiler can be another one.
    fn besides_configured(source: Option<PathBuf>, shared: Option<PathBuf>) -> Self {
        let mut places = Self::default();
        match source {
            Some(root) if root.is_dir() => places.source = Some(root),
            Some(root) => places.lost = Some(root),
            None => places.shared = shared,
        }
        places
    }

    /// The folders in the order in which an import looks for its file.
    fn roots(&self) -> Vec<PathBuf> {
        let roots = [&self.configured, &self.source, &self.shared];
        let mut found = Vec::new();
        for root in roots.into_iter().flatten() {
            let root = canonical_or_self(root.clone());
            if !found.contains(&root) {
                found.push(root);
            }
        }
        found
    }

    fn file(
        &self,
        module: &str,
        exists: impl Fn(&Path) -> bool,
    ) -> anyhow::Result<Option<PathBuf>> {
        let names = names_of(module);
        let find = || {
            let roots = self.roots();
            let mut files = roots
                .iter()
                .flat_map(|root| names.iter().map(|it| root.join(it)));
            files.find(|file| exists(file))
        };
        let is_known = own_text(module).is_some();
        if let (None, true, Some(lost)) = (find(), is_known, &self.lost) {
            anyhow::bail!(source_is_gone(lost));
        }
        let shared = self.shared.as_ref().filter(|_| is_known);
        let (None, Some(shared)) = (find(), shared) else {
            return Ok(find());
        };
        write_missing_std(shared)?;
        match find() {
            Some(file) => Ok(Some(file)),
            None => anyhow::bail!("{}; {RUN_SETUP}", other_version(shared)),
        }
    }

    fn for_tools(&self) -> anyhow::Result<PathBuf> {
        let mut existing = self.configured.iter().chain(&self.source);
        if let Some(root) = existing.find(|root| root.exists()) {
            return Ok(canonical_or_self(root.clone()));
        }
        if let Some(lost) = &self.lost {
            anyhow::bail!(source_is_gone(lost));
        }
        let shared = self.shared.as_ref().with_context(no_place)?;
        write_missing_std(shared)?;
        if version_in(shared) != own_version() {
            anyhow::bail!("{}; {RUN_SETUP}", other_version(shared));
        }
        Ok(canonical_or_self(shared.clone()))
    }

    fn other_std<'f>(&self, files: impl IntoIterator<Item = &'f Path>) -> Option<OtherStd> {
        let is = |place: &Option<PathBuf>, root: &Path| {
            let place = place.clone().map(canonical_or_self);
            place.is_some_and(|place| place == root)
        };
        let roots = self.roots();
        files.into_iter().find_map(|file| {
            let root = roots.iter().find(|root| file.starts_with(root))?;
            // A file with the other ending and the same text is the same module.
            let name = file.strip_prefix(root).ok().filter(|name| is_source(name));
            let own = name.and_then(|name| own_text(name.with_extension("").to_str()?));
            let is_shared = is(&self.shared, root);
            let help = if is_shared {
                RUN_SETUP
            } else if is(&self.configured, root) {
                "`LIYANA_STD_ROOT` names this folder: remove the variable, or give it the path of a standard library of this compiler"
            } else {
                "build the compiler again, because the `std/` in its source folder has changed"
            };
            let is_own = own.is_some_and(|text| {
                fs::read(file).is_ok_and(|found| found == text.as_bytes())
            });
            (!is_own).then(|| OtherStd {
                message: other_version(root),
                help,
                is_error: is_shared,
            })
        })
    }
}

/// A `std` that a program uses, and that the compiler was not built with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherStd {
    pub message: String,
    pub help: &'static str,
    /// Nobody chose this `std`: the compiler found it where its own one belongs. A `std`
    /// that somebody named or edits is only worth a warning.
    pub is_error: bool,
}

const RUN_SETUP: &str = "run `liyana setup` to install the standard library of this compiler";

fn other_version(root: &Path) -> String {
    format!(
        "the standard library in '{}' does not belong to this compiler: it is version {}, and liyana {} was built with version {}",
        crate::machine_paths::normalize_separators_path(root),
        version_in(root),
        env!("CARGO_PKG_VERSION"),
        own_version()
    )
}

fn source_is_gone(root: &Path) -> String {
    let root = crate::machine_paths::normalize_separators_path(root);
    format!(
        "this compiler is not installed, and the folder '{root}' that it was built with does not exist any more; build the compiler again, or run `liyana setup --std-root <folder>` and set `{ENV_STD_ROOT}` to that folder"
    )
}

/// The version of a `std` is a short hash of its modules. The number of the compiler does not
/// tell two of them apart: it stays the same from one release to the next. The ending of the
/// files does not count.
fn version_of<'f>(files: impl IntoIterator<Item = (&'f str, &'f [u8])>) -> String {
    let mut hash = Sha256::new();
    for (name, text) in files {
        for part in [without_ending(name).as_bytes(), text] {
            hash.update(part.len().to_le_bytes());
            hash.update(part);
        }
    }
    let hash = hash.finalize();
    hash.iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The text of a module of the own `std`, `io` for `std.io`.
fn own_text(module: &str) -> Option<&'static str> {
    let mut files = STD_FILES.iter();
    let own = files.find(|(name, _)| without_ending(name) == module);
    own.map(|(_, text)| *text)
}

fn own_version() -> String {
    version_of(
        STD_FILES
            .iter()
            .map(|(name, text)| (*name, text.as_bytes())),
    )
}

/// The version of the `std` in `root`. A file that nobody can read counts as an empty one.
fn version_in(root: &Path) -> String {
    let entries = fs::read_dir(root).into_iter().flatten().flatten();
    let names = entries.map(|entry| entry.file_name().to_string_lossy().into_owned());
    let is_module = |name: &String| !name.starts_with('.') && is_source(Path::new(name));
    let mut names: Vec<_> = names.filter(is_module).collect();
    names.sort();
    let read = |name: &String| fs::read(root.join(name)).unwrap_or_default();
    let texts: Vec<_> = names.iter().map(read).collect();
    let files = names.iter().zip(&texts);
    version_of(files.map(|(name, text)| (name.as_str(), text.as_slice())))
}

fn no_place() -> String {
    format!("cannot resolve global std install location; set {ENV_STD_ROOT} or {ENV_HOME}")
}

fn source_std_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("std")
}

/// Whether the running program is still where `cargo` built it. The tests and the
/// gates run copies of the compiler, which are in the build folder too.
fn is_in_build_folder() -> bool {
    static ANSWER: OnceLock<bool> = OnceLock::new();
    *ANSWER.get_or_init(|| {
        let folder = canonical_or_self(PathBuf::from(env!("LIYANA_BUILD_FOLDER")));
        env::current_exe().is_ok_and(|program| {
            let program = canonical_or_self(program);
            program.starts_with(folder) || is_in_folder_of_cargo(&program)
        })
    })
}

/// Whether `program` is in a folder that `cargo` builds in. The path that the build wrote
/// into the compiler does not lead there any more when it went through a link in a checkout
/// that is gone, or when somebody moved the folder.
fn is_in_folder_of_cargo(program: &Path) -> bool {
    let mut folders = program.ancestors().skip(1);
    folders.any(|folder| folder.join(".rustc_info.json").is_file())
}

fn configured_std_root() -> Option<PathBuf> {
    non_empty_env(ENV_STD_ROOT)
        .map(PathBuf::from)
        .map(canonical_or_self)
}

/// The folder of the user for `std`, packages and objects of earlier builds.
pub(crate) fn home_dir() -> Option<PathBuf> {
    if let Some(path) = non_empty_env(ENV_HOME) {
        return Some(canonical_or_self(PathBuf::from(path)));
    }

    folder_in_home(".liyana")
}

/// The folder that had this work before the language was called Liyana. Packages that are only
/// there are read from there, and nothing writes to it. `None` when a setting names the folder,
/// because that one is the same as before.
pub(crate) fn earlier_home_dir() -> Option<PathBuf> {
    match non_empty_env(ENV_HOME) {
        Some(_) => None,
        None => folder_in_home(".aic").filter(|folder| folder.is_dir()),
    }
}

pub(crate) fn folder_in_home(name: &str) -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| canonical_or_self(PathBuf::from(home).join(name)))
}

/// The folder for the objects of earlier builds. A compiler that is still in its build
/// folder keeps them there, so its tests do not touch the files of the user.
pub(crate) fn build_cache_place() -> Option<PathBuf> {
    if is_in_build_folder() && non_empty_env(ENV_HOME).is_none() {
        return Some(Path::new(env!("LIYANA_BUILD_FOLDER")).join("liyana-build-cache"));
    }
    Some(home_dir()?.join("cache").join("build"))
}

/// The `std` that all projects share.
fn shared_std_root() -> Option<PathBuf> {
    home_dir().map(|home| {
        home.join("toolchains")
            .join(env!("CARGO_PKG_VERSION"))
            .join("std")
    })
}

/// The folders with the modules of `std`.
pub fn std_import_roots() -> Vec<PathBuf> {
    Places::of_this_compiler().roots()
}

/// Includes the order of the roots, not just the first one. An import can fall
/// through to the next root, or begin to resolve after a previously missing file
/// appears. E2127 also names a version computed over *all* the files of a root.
///
/// This must not install a library, follow a directory link, or treat an unreadable
/// file like an empty one. Only the loader decides whether to trust a module.
pub(crate) fn std_fingerprint() -> io::Result<String> {
    static BUILT_WITH: OnceLock<String> = OnceLock::new();
    let mut hash = Sha256::new();
    let mut part = |bytes: &[u8]| {
        hash.update(bytes.len().to_le_bytes());
        hash.update(bytes);
    };
    part(BUILT_WITH.get_or_init(own_version).as_bytes());
    for root in std_import_roots() {
        part(b"root");
        part(root.as_os_str().as_encoded_bytes());
        if !root.try_exists()? {
            part(b"absent");
            continue;
        }
        part(b"present");
        let mut dirs = vec![root];
        while let Some(dir) = dirs.pop() {
            let mut files = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
            files.sort_by_key(|file| file.file_name());
            for file in files {
                let kind = file.file_type()?;
                let path = file.path();
                if kind.is_dir() {
                    dirs.push(path);
                    continue;
                }
                // A link can change a module's canonical name and whether its
                // contents are trusted without changing a single source byte.
                if kind.is_symlink() {
                    return Err(io::Error::other("link in the standard library"));
                }
                let name = file.file_name().to_ascii_lowercase();
                if !is_source(Path::new(&name)) {
                    continue;
                }
                if !kind.is_file() {
                    return Err(io::Error::other("not a regular standard library file"));
                }
                part(b"file");
                part(path.as_os_str().as_encoded_bytes());
                part(&fs::read(path)?);
            }
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// The file of a module of `std`, `io` for `std.io`. An installed compiler writes the
/// shared `std` when it is missing. `exists` says whether a file is there, also when only an
/// editor has it.
pub fn std_file(module: &str, exists: impl Fn(&Path) -> bool) -> anyhow::Result<Option<PathBuf>> {
    Places::of_this_compiler().file(module, exists)
}

/// The std that programs use.
pub fn default_std_root_for_tools() -> anyhow::Result<PathBuf> {
    Places::of_this_compiler().for_tools()
}

/// The first `std` with one of `files` that this compiler was not built with.
pub fn other_std<'f>(files: impl IntoIterator<Item = &'f Path>) -> Option<OtherStd> {
    Places::of_this_compiler().other_std(files)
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
        // Another `liyana` was faster.
        Err(_) if has_files() => Ok(()),
        written => written.with_context(|| {
            format!(
                "cannot write the standard library to {}; set {ENV_HOME} to a folder that `liyana` can write to",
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
/// has only sources with modules of `std`.
fn file_of_no_std(folder: &Path) -> anyhow::Result<Option<PathBuf>> {
    let mut entries = fs::read_dir(folder)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.path());
    for entry in entries {
        // macOS writes these: the second kind next to each file on a drive with exFAT.
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" || name.starts_with("._") {
            continue;
        }
        let is_std_file = is_source(&entry.path())
            && fs::read_to_string(entry.path())
                .is_ok_and(|text| text.lines().any(|line| line.starts_with("module std.")));
        if !is_std_file {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

fn canonical_or_self(path: PathBuf) -> PathBuf {
    fs::canonicalize(&path).unwrap_or(path)
}

fn non_empty_env(name: &str) -> Option<String> {
    let value = settings::var(name).ok()?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        file_of_no_std, install_std, is_in_folder_of_cargo, own_text, own_version, version_in,
        write_missing_std, Places, STD_FILES,
    };
    use crate::source_files::{names_of, with_other_ending};
    use std::fs;
    use std::path::{Path, PathBuf};
    use tempfile::{tempdir, TempDir};

    /// `folder/<name>` with the module `std.io` that has `text`.
    fn std_with(folder: &TempDir, name: &str, text: &str) -> PathBuf {
        let root = folder.path().canonicalize().expect("path").join(name);
        fs::create_dir_all(&root).expect("make std");
        fs::write(root.join("io.liy"), format!("module std.io;\n{text}")).expect("write io");
        root
    }

    #[test]
    fn an_import_looks_in_the_places_in_their_order() {
        let folder = tempdir().expect("tempdir");
        let [configured, source, shared] =
            ["configured", "source", "shared"].map(|it| std_with(&folder, it, ""));
        let mut places = Places {
            configured: Some(configured.clone()),
            shared: Some(shared.clone()),
            ..Places::default()
        };
        assert_eq!(places.roots(), [configured.clone(), shared.clone()]);
        let file = places.file("io", Path::exists).expect("file");
        assert_eq!(file, Some(configured.join("io.liy")));
        assert_eq!(places.for_tools().expect("std"), configured);

        places.configured = None;
        let file = places.file("io", Path::exists).expect("file");
        assert_eq!(file, Some(shared.join("io.liy")));
        // The tools take no `std` that is not the one of the compiler.
        let error = places.for_tools().expect_err("another std").to_string();
        assert!(error.contains("run `liyana setup`"), "{error}");

        // A compiler in its build folder does not know the shared folder.
        let of_build = Places::besides_configured(Some(source.clone()), Some(shared));
        assert_eq!(of_build.shared, None);
        assert_eq!(of_build.source, Some(source.clone()));
        let mut places = Places {
            source: Some(source.clone()),
            ..Places::default()
        };
        assert_eq!(places.roots(), std::slice::from_ref(&source));
        assert_eq!(places.for_tools().expect("std"), source);
        // A file that only an editor has.
        let new = source.join("new.liy");
        let file = places.file("new", |file| file == new).expect("file");
        assert_eq!(file, Some(new));
        // A file with the present ending comes before an old one, but not before a place.
        fs::write(source.join("io.aic"), "module std.io;\n").expect("write io");
        fs::rename(configured.join("io.liy"), configured.join("io.aic")).expect("rename io");
        let file = places.file("io", Path::exists).expect("file");
        assert_eq!(file, Some(source.join("io.liy")));
        let named = Places {
            configured: Some(configured.clone()),
            ..places.clone()
        };
        let file = named.file("io", Path::exists).expect("file");
        assert_eq!(file, Some(configured.join("io.aic")));
        // Two places can be one folder.
        places.configured = Some(source.clone());
        assert_eq!(places.roots(), [source]);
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
        let places = Places {
            shared: Some(shared.clone()),
            ..Places::default()
        };
        // A module that no `std` has is no reason to write one.
        let file = places.file("nothing", Path::exists).expect("file");
        assert_eq!(file, None);
        assert!(!shared.exists());

        let file = places.file("io", Path::exists).expect("file").expect("io");
        assert_eq!(
            fs::read_to_string(&file).expect("read"),
            own_text("io").expect("io")
        );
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
        let places = Places {
            shared: Some(shared.clone()),
            ..Places::default()
        };
        // It has no `math.liy`.
        let error = places.file("math", Path::exists).expect_err("no file");
        let error = error.to_string();
        assert!(
            error.contains("does not belong to this compiler"),
            "{error}"
        );
        assert!(error.contains("run `liyana setup`"), "{error}");
        assert_eq!(fs::read_dir(&shared).expect("std").count(), 1);
    }

    #[test]
    fn a_compiler_without_its_source_folder_takes_no_other_std() {
        let folder = tempdir().expect("tempdir");
        let shared = std_with(&folder, "shared", "");
        let source = folder.path().join("checkout/std");
        let places = Places::besides_configured(Some(source.clone()), Some(shared.clone()));
        let of_import = places.file("io", Path::exists).expect_err("no std");
        for error in [of_import, places.for_tools().expect_err("no std")] {
            let error = error.to_string();
            let folder = source.to_string_lossy();
            for part in [
                &*folder,
                "does not exist",
                "build the compiler again",
                "LIYANA_STD_ROOT",
            ] {
                assert!(error.contains(part), "{error}");
            }
        }
        // A module that no `std` has, and a `std` that somebody named.
        assert_eq!(places.file("nothing", Path::exists).expect("no file"), None);
        let named = Places {
            configured: Some(shared.clone()),
            ..places
        };
        let file = named.file("io", Path::exists).expect("file");
        assert_eq!(file, Some(shared.join("io.liy")));
        assert_eq!(named.for_tools().expect("std"), shared);

        // An installed compiler does not need the folder.
        let installed = Places::besides_configured(None, Some(shared.clone()));
        let file = installed.file("io", Path::exists).expect("file");
        assert_eq!(file, Some(shared.join("io.liy")));
    }

    #[test]
    fn a_folder_of_cargo_has_its_mark() {
        let folder = tempdir().expect("tempdir");
        let program = folder.path().join("target/debug/liyana");
        assert!(!is_in_folder_of_cargo(&program));
        fs::create_dir_all(folder.path().join("target")).expect("make folder");
        fs::write(folder.path().join("target/.rustc_info.json"), "{}").expect("write mark");
        assert!(is_in_folder_of_cargo(&program));
        assert!(!is_in_folder_of_cargo(&folder.path().join("bin/liyana")));
    }

    #[test]
    fn the_version_of_a_std_is_the_one_of_its_files() {
        let folder = tempdir().expect("tempdir");
        let root = folder.path().join("std");
        install_std(Some(&root)).expect("install std");
        assert_eq!(version_in(&root), own_version());
        // The ending does not count, because it changes no program.
        let names = names_of("io").map(|name| root.join(name));
        let there = names.iter().find(|file| file.exists()).expect("io");
        let other = with_other_ending(there).expect("the other name");
        fs::rename(there, other).expect("rename");
        assert_eq!(version_in(&root), own_version());
        // Another file, another name and another text each give another version.
        let mut versions = vec![own_version()];
        for (name, text) in [("new.liy", ""), ("other.liy", ""), ("other.liy", "a")] {
            fs::write(root.join(name), text).expect("write file");
            versions.push(version_in(&root));
        }
        versions.sort();
        versions.dedup();
        assert_eq!(versions.len(), 4);
        assert!(versions.iter().all(|it| it.len() == 8));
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
        let error = places.file("io", Path::exists).expect_err("no folder");
        let error = format!("{error:#}");
        assert!(
            error.contains("cannot write the standard library"),
            "{error}"
        );
        assert!(error.contains("LIYANA_HOME"), "{error}");
    }

    #[test]
    fn each_std_of_another_compiler_gets_a_message() {
        let folder = tempdir().expect("tempdir");
        let [old, own] = ["old", "own"].map(|it| std_with(&folder, it, "// Old.\n"));
        fs::write(own.join("io.liy"), own_text("io").expect("io")).expect("write io");
        let help = |places: Places, file: &Path| {
            let found = places.other_std([file]);
            found.map(|it| {
                let message = "does not belong to this compiler";
                assert!(it.message.contains(message), "{}", it.message);
                // Only the shared `std` comes without a decision of somebody.
                assert_eq!(it.is_error, it.help.contains("liyana setup"));
                assert!(it.message.contains(&own_version()), "{}", it.message);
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
        let io = old.join("io.liy");
        for (places, expected) in [
            (configured(&old), "LIYANA_STD_ROOT"),
            (source(&old), "build the compiler again"),
            (shared(&old), "liyana setup"),
        ] {
            let found = help(places.clone(), &io).expect("a message");
            assert!(found.contains(expected), "{found}");
            // A module that the compiler does not know is of another one too.
            let new = old.join("new.liy");
            assert_eq!(help(places, &new), Some(found));
        }
        for places in [configured(&own), source(&own), shared(&own)] {
            assert_eq!(help(places.clone(), &own.join("io.liy")), None);
            // A file of the project is no file of `std`.
            assert_eq!(help(places, &folder.path().join("main.liy")), None);
        }
    }

    #[test]
    fn setup_replaces_read_only_files_and_no_other_folder() {
        let folder = tempdir().expect("tempdir");
        let destination = std_with(&folder, "toolchain/std", "// Old.\n");
        let io = destination.join("io.liy");
        for _ in 0..2 {
            fs::write(destination.join("._io.liy"), [0, 5, 22, 7]).expect("write ._io.liy");
            let installed = install_std(Some(&destination)).expect("install std");
            assert_eq!(installed, destination);
            assert_eq!(
                fs::read_to_string(&io).expect("io"),
                own_text("io").expect("io")
            );
            assert!(fs::metadata(&io).expect("io").permissions().readonly());
        }
        let around = fs::read_dir(destination.parent().expect("folder"));
        assert_eq!(around.expect("folder").count(), 1);

        let project = folder.path().join("project");
        fs::create_dir_all(&project).expect("make project");
        fs::write(project.join("main.liy"), "module app.main;\n").expect("write main");
        assert!(file_of_no_std(&project).expect("folder").is_some());
        assert!(install_std(Some(&project)).is_err());
        assert!(project.join("main.liy").exists());
    }
}
