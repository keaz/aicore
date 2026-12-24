use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub const ENV_AIC_HOME: &str = "AIC_HOME";
pub const ENV_AIC_STD_ROOT: &str = "AIC_STD_ROOT";

pub fn bundled_std_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("std")
}

pub fn configured_std_root() -> Option<PathBuf> {
    non_empty_env(ENV_AIC_STD_ROOT)
        .map(PathBuf::from)
        .map(canonical_or_self)
}

pub fn aic_home_dir() -> Option<PathBuf> {
    if let Some(path) = non_empty_env(ENV_AIC_HOME) {
        return Some(canonical_or_self(PathBuf::from(path)));
    }

    env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| canonical_or_self(PathBuf::from(home).join(".aic")))
}

pub fn default_global_std_root() -> Option<PathBuf> {
    aic_home_dir().map(|home| {
        home.join("toolchains")
            .join(env!("CARGO_PKG_VERSION"))
            .join("std")
    })
}

pub fn preferred_global_std_root() -> Option<PathBuf> {
    configured_std_root().or_else(default_global_std_root)
}

pub fn std_import_roots(project_root: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();

    if let Some(configured_root) = configured_std_root() {
        roots.push(configured_root);
    }

    roots.push(project_root.join("std"));
    roots.push(bundled_std_root());
    if let Some(global_root) = default_global_std_root() {
        roots.push(global_root);
    }

    dedup_paths(roots)
}

/// The std that a program without an own `std/` uses.
pub fn default_std_root_for_tools() -> PathBuf {
    let mut roots = configured_std_root()
        .into_iter()
        .chain([bundled_std_root()])
        .chain(default_global_std_root());
    roots
        .find(|root| root.exists())
        .unwrap_or_else(bundled_std_root)
}

/// The files of the std that this compiler was built with (`src/build.rs`).
const STD_FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/std_files.rs"));

/// Whether `file` in the std folder `root` is a file of the std that this compiler
/// was built with.
pub fn is_own_std_file(root: &Path, file: &Path) -> bool {
    let mut files = STD_FILES.iter();
    let own = files.find(|(name, _)| root.join(name) == file);
    own.is_some_and(|(_, text)| fs::read(file).is_ok_and(|found| found == text.as_bytes()))
}

/// Writes the std of this compiler to `std_root_override`, or to the place where
/// the compiler looks for it.
pub fn install_std(std_root_override: Option<&Path>) -> anyhow::Result<PathBuf> {
    let destination = std_root_override
        .map(|path| canonical_or_self(path.to_path_buf()))
        .or_else(preferred_global_std_root)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "cannot resolve global std install location; set {} or {}",
                ENV_AIC_STD_ROOT,
                ENV_AIC_HOME
            )
        })?;

    if canonical_or_self(bundled_std_root()) == destination {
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
        fs::remove_dir_all(&destination)?;
    }
    fs::create_dir_all(&destination)?;
    for (name, text) in STD_FILES {
        fs::write(destination.join(name), text)?;
    }

    Ok(destination)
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

fn dedup_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut deduped = Vec::new();
    for path in paths {
        let canonical = canonical_or_self(path);
        if deduped.iter().all(|known| known != &canonical) {
            deduped.push(canonical);
        }
    }
    deduped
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
    use super::{
        bundled_std_root, default_global_std_root, install_std, std_import_roots, ENV_AIC_HOME,
        ENV_AIC_STD_ROOT,
    };
    use std::fs;
    use std::path::Path;
    use std::sync::{Mutex, OnceLock};
    use tempfile::tempdir;

    #[test]
    fn install_std_writes_bundled_std_tree_to_destination() {
        let temp = tempdir().expect("tempdir");
        let destination = temp.path().join("toolchain/std");

        let installed = install_std(Some(&destination)).expect("install std");
        assert_eq!(installed, destination);
        assert!(installed.join("io.aic").exists());

        let installed_io = fs::read_to_string(installed.join("io.aic")).expect("read io");
        let bundled_io =
            fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("std/io.aic"))
                .expect("read bundled io");
        assert_eq!(installed_io, bundled_io);
    }

    #[test]
    fn std_import_roots_honor_explicit_std_override_first() {
        let lock = env_lock();

        let temp = tempdir().expect("tempdir");
        let explicit_root = temp.path().join("custom-std");
        let project_root = temp.path().join("project");

        let previous = std::env::var(ENV_AIC_STD_ROOT).ok();
        std::env::set_var(
            ENV_AIC_STD_ROOT,
            explicit_root.to_string_lossy().to_string(),
        );

        let roots = std_import_roots(&project_root);

        if let Some(value) = previous {
            std::env::set_var(ENV_AIC_STD_ROOT, value);
        } else {
            std::env::remove_var(ENV_AIC_STD_ROOT);
        }

        drop(lock);

        assert!(!roots.is_empty());
        assert_eq!(roots[0], explicit_root);
        let expected_project_std =
            fs::canonicalize(project_root.join("std")).unwrap_or(project_root.join("std"));
        assert!(roots.iter().any(|root| root == &expected_project_std));
    }

    #[test]
    fn std_import_roots_prefer_project_and_bundled_before_default_global() {
        let lock = env_lock();
        let temp = tempdir().expect("tempdir");
        let project_root = temp.path().join("project");
        fs::create_dir_all(project_root.join("std")).expect("create project std");

        let previous_std_root = std::env::var(ENV_AIC_STD_ROOT).ok();
        let previous_home = std::env::var(ENV_AIC_HOME).ok();
        std::env::remove_var(ENV_AIC_STD_ROOT);
        std::env::set_var(
            ENV_AIC_HOME,
            temp.path().join("home").to_string_lossy().to_string(),
        );

        let roots = std_import_roots(&project_root);

        if let Some(value) = previous_std_root {
            std::env::set_var(ENV_AIC_STD_ROOT, value);
        } else {
            std::env::remove_var(ENV_AIC_STD_ROOT);
        }
        if let Some(value) = previous_home {
            std::env::set_var(ENV_AIC_HOME, value);
        } else {
            std::env::remove_var(ENV_AIC_HOME);
        }

        drop(lock);

        assert!(!roots.is_empty());
        let expected_project_std =
            fs::canonicalize(project_root.join("std")).unwrap_or(project_root.join("std"));
        assert_eq!(roots[0], expected_project_std);
        // Roots are canonicalized; on Windows that adds a `\\?\` prefix to the bundled path.
        let expected_bundled_std =
            fs::canonicalize(bundled_std_root()).unwrap_or_else(|_| bundled_std_root());
        assert!(
            roots.iter().any(|root| root == &expected_bundled_std),
            "bundled std root should be present"
        );
        if let Some(default_global) = default_global_std_root() {
            let default_global = fs::canonicalize(&default_global).unwrap_or(default_global);
            let bundled_idx = roots.iter().position(|root| root == &expected_bundled_std);
            let global_idx = roots.iter().position(|root| root == &default_global);
            if let (Some(bundled_idx), Some(global_idx)) = (bundled_idx, global_idx) {
                assert!(
                    bundled_idx < global_idx,
                    "bundled std should take precedence over default global std"
                );
            }
        }
    }

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .expect("env lock")
    }
}
