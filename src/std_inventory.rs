//! The files that a folder of the standard library has.
//!
//! `src/build.rs` puts them into the compiler. A wrong file ends the build there, because
//! nobody would see it later: `liyana setup` writes what the compiler has.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::source_files::{is_source, without_ending};

/// The names of the modules in `root`, `io` for `std.io`, each with the name of its file.
pub fn modules_in(root: &Path) -> io::Result<BTreeMap<String, String>> {
    let mut modules = BTreeMap::new();
    let mut names = Vec::new();
    for entry in fs::read_dir(root)? {
        let name = entry?.file_name().into_string();
        names.push(name.map_err(|name| wrong(root, format!("{name:?} is not UTF-8")))?);
    }
    names.sort();
    for name in names {
        // macOS writes files such as `._io.liy` on a drive with exFAT.
        if name.starts_with('.') || !is_source(Path::new(&name)) {
            continue;
        }
        let module = without_ending(&name).to_string();
        let text = fs::read_to_string(root.join(&name))?;
        if !text
            .lines()
            .any(|line| line == format!("module std.{module};"))
        {
            let message = format!("`{name}` has no line `module std.{module};`");
            return Err(wrong(root, message));
        }
        if let Some(other) = modules.insert(module, name.clone()) {
            let message = format!("`{other}` and `{name}` are one module: delete the old one");
            return Err(wrong(root, message));
        }
    }
    if modules.is_empty() {
        return Err(wrong(root, "it has no module".to_string()));
    }
    Ok(modules)
}

fn wrong(root: &Path, message: String) -> io::Error {
    io::Error::other(format!(
        "the standard library in {}: {message}",
        root.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::{tempdir, TempDir};

    fn std_with(files: &[(&str, &str)]) -> TempDir {
        let folder = tempdir().expect("tempdir");
        for (name, text) in files {
            fs::write(folder.path().join(name), text).expect("write a file");
        }
        folder
    }

    fn error_of(files: &[(&str, &str)]) -> String {
        let folder = std_with(files);
        modules_in(folder.path()).expect_err("an error").to_string()
    }

    #[test]
    fn a_file_with_each_ending_is_a_module() {
        let folder = std_with(&[
            ("io.liy", "module std.io;\n"),
            ("map.aic", "// About maps.\nmodule std.map;\n"),
            ("._io.liy", "\u{5}"),
            ("notes.txt", "module std.notes;\n"),
        ]);
        let found = modules_in(folder.path()).expect("modules");
        let found: Vec<_> = found.iter().map(|(a, b)| (&**a, &**b)).collect();
        assert_eq!(found, [("io", "io.liy"), ("map", "map.aic")]);
    }

    #[test]
    fn a_wrong_file_is_an_error_with_its_name() {
        let io = "module std.io;\n";
        let twice = error_of(&[("io.aic", io), ("io.liy", io)]);
        assert!(
            twice.contains("`io.aic` and `io.liy` are one module"),
            "{twice}"
        );
        let other = error_of(&[("oi.liy", io)]);
        assert!(
            other.contains("`oi.liy` has no line `module std.oi;`"),
            "{other}"
        );
        assert!(error_of(&[]).contains("it has no module"));
        assert!(modules_in(Path::new("no/such/folder")).is_err());
    }

    /// The compiler has each module of the source folder, and no other one.
    #[test]
    fn the_compiler_has_the_modules_of_its_source() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
        let there = modules_in(&source).expect("modules");
        let own = crate::toolchain::STD_FILES.iter();
        let own = own.map(|(name, _)| (without_ending(name).to_string(), name.to_string()));
        assert_eq!(own.collect::<BTreeMap<_, _>>(), there);
        for module in [
            "io", "iterator", "option", "result", "string", "traits", "vec",
        ] {
            assert!(there.contains_key(module), "{module}");
        }
    }
}
